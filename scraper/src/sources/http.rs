//! HTTP shared by the sources.

use anyhow::{anyhow, Result};
use reqwest::{Client, StatusCode};
use std::time::Duration;

/// When a site still blocks us (403/429), wait this long and try again, this many times.
const BLOCKED_WAIT: Duration = Duration::from_secs(180);
const BLOCKED_TRIES: u32 = 10;

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) job-search/0.1")
        .build()?)
}

/// GET with retries and backoff for transient failures; a 404 is an empty body.
pub async fn fetch(client: &Client, url: &str) -> Result<String> {
    let mut last_err = anyhow!("no attempts");
    for attempt in 0..4u32 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(2u64.pow(attempt))).await;
        }
        match client.get(url).send().await {
            Ok(r) if r.status().is_success() => return Ok(r.text().await?),
            Ok(r) if r.status() == StatusCode::NOT_FOUND => return Ok(String::new()),
            Ok(r) => last_err = anyhow!("HTTP {}", r.status()),
            Err(e) => last_err = e.into(),
        }
    }
    Err(last_err)
}

/// `fetch`, but riding out a site's rate limit instead of giving up.
pub async fn fetch_patiently(client: &Client, url: &str, source: &str) -> Result<String> {
    let mut tries = 1;
    loop {
        match fetch(client, url).await {
            Ok(body) => return Ok(body),
            Err(e) if tries < BLOCKED_TRIES && (e.to_string().contains("403") || e.to_string().contains("429")) => {
                eprintln!("{source}: rate-limited ({e}); waiting {}s", BLOCKED_WAIT.as_secs());
                tokio::time::sleep(BLOCKED_WAIT).await;
                tries += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

