//! jobs.apple.com, via the JSON API its own search page calls.
//!
//! 1. GET  /api/v1/CSRFToken      -> `x-apple-csrf-token` header + session cookie
//! 2. POST /api/v1/search         -> 20 results per page, each with `id` and `jobSummary`
//! 3. GET  /api/v1/jobDetails/id  -> qualifications (years) and the "Pay & Benefits" footer

use crate::{db, extract, Config, Job};
use anyhow::{bail, Context, Result};
use futures::{stream, StreamExt};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use tokio::sync::RwLock;

const BASE: &str = "https://jobs.apple.com";
const COMPANY: &str = "apple";

#[derive(Deserialize)]
struct SearchEnvelope {
    res: SearchRes,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchRes {
    #[serde(default)]
    search_results: Vec<SearchResult>,
    #[serde(default)]
    total_records: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchResult {
    id: String,
    posting_title: String,
    job_summary: Option<String>,
    transformed_posting_title: Option<String>,
    #[serde(rename = "postDateInGMT")]
    post_date_in_gmt: Option<String>,
    #[serde(default)]
    locations: Vec<Location>,
}

#[derive(Deserialize)]
struct Location {
    name: Option<String>,
}

struct Session {
    client: Client,
    token: RwLock<String>,
}

impl Session {
    async fn new() -> Result<Self> {
        let client = Client::builder()
            .cookie_store(true)
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) job-search/0.1")
            .build()?;
        let token = fetch_token(&client).await?;
        Ok(Self { client, token: RwLock::new(token) })
    }

    async fn refresh(&self) -> Result<()> {
        *self.token.write().await = fetch_token(&self.client).await?;
        Ok(())
    }

    /// Send a request, refreshing the CSRF token once if the session expired
    /// and retrying transient failures with backoff.
    async fn send(&self, build: impl Fn(&Client, &str) -> reqwest::RequestBuilder) -> Result<Value> {
        let mut last_err = None;
        for attempt in 0..4u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(2u64.pow(attempt))).await;
            }
            let token = self.token.read().await.clone();
            match build(&self.client, &token).send().await {
                Ok(r) if r.status().is_success() => return Ok(r.json().await?),
                Ok(r) if matches!(r.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                    self.refresh().await?;
                    last_err = Some(anyhow::anyhow!("HTTP {}", r.status()));
                }
                Ok(r) => last_err = Some(anyhow::anyhow!("HTTP {}", r.status())),
                Err(e) => last_err = Some(e.into()),
            }
        }
        Err(last_err.unwrap())
    }
}

async fn fetch_token(client: &Client) -> Result<String> {
    let resp = client.get(format!("{BASE}/api/v1/CSRFToken")).send().await?;
    match resp.headers().get("x-apple-csrf-token") {
        Some(v) => Ok(v.to_str()?.to_string()),
        None => bail!("no CSRF token in response (HTTP {})", resp.status()),
    }
}

pub async fn scrape(cfg: &Config, pool: &PgPool) -> Result<usize> {
    let session = Session::new().await.context("starting Apple session")?;
    let mut saved = 0usize;
    let mut page = 1u32;

    loop {
        if cfg.max_pages > 0 && page > cfg.max_pages {
            break;
        }
        let body = json!({
            "query": "",
            "filters": { "locations": cfg.apple_locations },
            "page": page,
            "locale": "en-us",
            "sort": "newest",
            "format": { "longDate": "MMMM D, YYYY", "mediumDate": "MMM D, YYYY" }
        });
        let raw = session
            .send(|c, t| {
                c.post(format!("{BASE}/api/v1/search"))
                    .header("x-apple-csrf-token", t)
                    .header("origin", BASE)
                    .header("referer", format!("{BASE}/en-us/search"))
                    .json(&body)
            })
            .await
            .with_context(|| format!("search page {page}"))?;
        let res = serde_json::from_value::<SearchEnvelope>(raw)?.res;
        if res.search_results.is_empty() {
            break;
        }
        let pages = res.total_records.div_ceil(20);
        println!("apple: page {page}/{pages} ({} jobs total)", res.total_records);

        let jobs: Vec<Result<Job>> = stream::iter(res.search_results)
            .map(|r| {
                let session = &session;
                async move {
                    tokio::time::sleep(cfg.delay).await;
                    let detail = session
                        .send(|c, t| {
                            c.get(format!("{BASE}/api/v1/jobDetails/{}", r.id))
                                .query(&[("locale", "en-us")])
                                .header("x-apple-csrf-token", t)
                        })
                        .await
                        .with_context(|| format!("details for {}", r.id))?;
                    Ok(to_job(r, &detail["res"]))
                }
            })
            .buffer_unordered(cfg.concurrency)
            .collect()
            .await;

        for job in jobs {
            match job {
                Ok(job) => {
                    db::upsert(pool, &job).await.with_context(|| format!("saving {}", job.external_id))?;
                    saved += 1;
                }
                // One bad posting shouldn't stop the run.
                Err(e) => eprintln!("apple: skipped: {e:#}"),
            }
        }

        if u64::from(page) >= pages {
            break;
        }
        page += 1;
    }
    Ok(saved)
}

fn to_job(r: SearchResult, d: &Value) -> Job {
    let s = |k: &str| d[k].as_str().unwrap_or_default();

    // Required years usually sit in the minimum qualifications; fall back to the rest.
    let years_experience = extract::years_of_experience(s("minimumQualifications"))
        .or_else(|| extract::years_of_experience(s("preferredQualifications")))
        .or_else(|| extract::years_of_experience(s("description")));

    let pay_html = pay_section(d).unwrap_or_default();
    let compensation = extract::compensation(&pay_html);

    let slug = r.transformed_posting_title.unwrap_or_default();
    Job {
        company: COMPANY.into(),
        url: Some(format!("{BASE}/en-us/details/{}/{slug}", r.id)),
        external_id: r.id,
        title: r.posting_title,
        summary: r.job_summary.or_else(|| d["jobSummary"].as_str().map(String::from)),
        years_experience,
        compensation,
        location: r.locations.into_iter().filter_map(|l| l.name).next(),
        posted_at: r.post_date_in_gmt,
    }
}

/// The "Pay & Benefits" footer: postingFooters[].localizations.<locale>[].{name, content}.
fn pay_section(d: &Value) -> Option<String> {
    d["postingFooters"]
        .as_array()?
        .iter()
        .filter_map(|f| f["localizations"].as_object())
        .flat_map(|locs| locs.values())
        .filter_map(Value::as_array)
        .flatten()
        .find(|item| {
            item["name"].as_str().is_some_and(|n| n.to_lowercase().contains("pay"))
        })
        .and_then(|item| item["content"].as_str().map(String::from))
}
