# job-search

A Rust scraper that collects job posts and stores them in Postgres (hosted on Supabase), run with Docker Compose.

| Source | What it scrapes | How |
|---|---|---|
| `apple` | jobs.apple.com, US postings (~4,800) | the site's JSON search and job-detail API |
| `google` | Google careers, US postings (~1,600 of ~2,900 worldwide) | the published jobs sitemap, then each job page's embedded data (Google's robots.txt disallows paging through search results but allows job pages) |
| `anthropic` | Anthropic careers, US postings (~555 of ~720) | Greenhouse's public job board API (one request for every job) |
| `openai` | OpenAI careers, US postings (~680 of ~900) | Ashby's public job posting API (one request for every job, pay as structured numbers) |
| `nvidia` | NVIDIA careers, US postings (~1,480 of ~2,660) | jobs.nvidia.com's public Eightfold search API (10 jobs a page, then one request per job). NVIDIA's Workday board sits behind a Cloudflare bot challenge, so it isn't used |
| `amazon` | amazon.jobs, US postings only | the site's search JSON, which carries qualifications and pay, 100 jobs a page. The search stops at 10,000 results, so it runs once per state |
| `microsoft` | Microsoft careers, US postings | the site's sitemap for job ids, then the Eightfold `position_details` API once per job (its search API answers 429 to scripts) |
| `netflix` | Netflix careers, US postings | the site's Eightfold `/api/apply/v2/jobs` list (10 a page), then one request per job, one at a time because it rate-limits |

| `xai` | xAI roles, all US | SpaceX's public Greenhouse board (xAI is part of SpaceX; x.ai/careers links there), keeping jobs whose program is `SpaceXSI`. Years from "Basic qualifications", pay from "Compensation and benefits" |
| `cohere`, `mistral`, `thinking_machines`, `reflection` | Cohere, Mistral AI, Thinking Machines Lab and Reflection AI, US postings | Ashby's public job posting API, like `openai`. Pay from Ashby's structured numbers (Cohere), else the salary line in the description (Thinking Machines). Mistral and Reflection AI publish no US pay, so they're stored but not charted |

On the dashboard, Amazon, Apple, Google, Microsoft, Netflix and NVIDIA sit under **Big Tech**; Anthropic, Cohere, Mistral AI, OpenAI, Reflection AI, Thinking Machines and xAI under **AI Labs**. Google DeepMind posts on Google's careers site, so its roles are counted under Google. Safe Superintelligence's Ashby board has no open roles.

Meta and Tesla aren't scraped. Meta's job pages carry no pay; it loads later through Meta's internal GraphQL API. Tesla's site refuses automated requests, robots.txt included.

Put the database connection string in `.env` (git-ignored); percent-encode special characters in the password. For Supabase, use the **session pooler** (IPv4, port 5432) from the project's Connect dialog:

```bash
DATABASE_URL=postgresql://postgres.<project>:<password>@aws-1-<region>.pooler.supabase.com:5432/postgres?sslmode=require
```

Supabase's direct host (`db.<project>.supabase.co`) is IPv6-only and proved unreliable from this server, so the pooler is the default. Session mode supports prepared statements; the transaction pooler (port 6543) doesn't, so don't use it. The scraper creates the `jobs` table on first run, and any Postgres works.

```bash
docker compose up --build                         # full run, all sources: about 2h (Apple ~1h, Google ~6 min, Anthropic + OpenAI ~3 min, NVIDIA ~40 min, throttled to one request a second because the site rate-limits)
SOURCES=google docker compose run --rm scraper    # one source only
MAX_PAGES=2 docker compose up --build             # quick test: 40 jobs per source
```

Query the results in the Supabase SQL editor or Table editor, or from a shell:

```bash
set -a && . ./.env && set +a && docker run --rm --network host postgres:17 psql "$DATABASE_URL" -c "SELECT company, title, years_experience, compensation_min, compensation_max, url FROM jobs LIMIT 20;"
```

Row-level security is enabled on `jobs` with no policies, so Supabase's public web API (anon/authenticated keys) can't read or write it; the database owner login used here can. Add a policy if you want the API to read it.

## Table `jobs`

| column | Apple | Google | Anthropic | OpenAI | NVIDIA | Amazon | Microsoft | Netflix |
|---|---|---|---|---|---|---|---|---|
| `company` | `apple` | `google` | `anthropic` | `openai` | `nvidia` | `amazon` | `microsoft` | `netflix` |
| `title` | `postingTitle` | job title | job title | job title | job title | job title | job title | job title |
| `summary` | `jobSummary` | "About the job", without the pay line | the role description, without the "About Anthropic" intro and pay section | the description, without the closing "About OpenAI" section | the description, up to the pay and company boilerplate | the description | the description, up to the pay line | the description, up to the inclusion statement |
| `years_experience` | highest "N years" in minimum qualifications (falls back to preferred, then description) | highest "N years" in minimum qualifications (falls back to all qualifications) | highest "N years" in the role description | same | highest "N years" under "What we need to see" (falls back to the description) | highest "N years" in basic qualifications | highest "N years" in minimum qualifications (years for a bachelor's degree) | highest "N years" before the nice-to-haves and pay paragraph |
| `compensation_min` / `_max` | base pay range from "Pay & Benefits" | US base salary range from the pay line | "Annual Salary" range (on-target earnings for sales roles) | the salary component of the published pay | lowest and highest figure across every level listed (e.g. Level 4 and Level 5) | lowest and highest figure across every location listed | the typical US base pay range (not the Bay Area / New York one) | the role's salary range (Netflix pays no bonus) |
| `compensation_currency` | `USD` | `USD` | `USD` | as published (US roles are `USD`) | as published | as published | `USD` | `USD` |
| `compensation_text` | the sentence the range came from | same | same | the pay summary, e.g. `$207K – $285K • Offers Equity` | the pay line, e.g. `187,500 USD – 364,000 USD for Level 4; and …` | every location's pay line, `; `-separated | the pay line | the pay sentence |
| `location` | first location | all locations, `; `-separated | the posting's location text | primary location | all locations, `; `-separated | primary location | all locations, `; `-separated | all locations, `; `-separated |
| `url`, `posted_at` | job page, posting date | job page, posting date | job page, first published | job page, published | job page, posting date | job page, posting date | job page, posting date | job page, creation date |
| `first_seen_at`, `scraped_at` | first and latest time the job was scraped | same | same | same | same | same | same | same |

Rows are upserted on `(company, external_id)`, so rerunning refreshes existing jobs instead of duplicating them. Jobs that disappear from a site stay in the table with an old `scraped_at`.

Compensation is stored as published: a few postings (mostly Apple and Amazon hourly roles and NVIDIA internships, plus a handful at OpenAI and Microsoft) give `$/hr` figures, which you can spot by `/hr` in `compensation_text`. Microsoft internships pay by the month; those end in `(/mo)`. Postings without a pay range or a stated number of years have `NULL` there.

## Dashboard

The dashboard is deployed on Vercel at https://job-search-orange.vercel.app (Container preset, Root Directory `dashboard`, built from `dashboard/Dockerfile.vercel`; needs `DATABASE_URL`, `APP_KEY` and `APP_URL`; `APP_URL` must match the site address exactly, so update it and redeploy after a rename or domain change, or every page returns 400). The compose service below is optional and sits behind the `dashboard` profile, so `docker compose up` doesn't start it.

`dashboard/` is a [Laravel Rust](https://laravel.com/rust) (beta, `laravel-rust` 0.3) app that charts required years of experience against the median advertised minimum and maximum base pay, for all companies or one. Hourly and monthly-paid roles are excluded, and every year is charted, however few postings back it (the tooltip gives the count).

```bash
docker compose --profile dashboard up -d --build dashboard   # first build compiles for ~10–15 min
```

By default it listens on `127.0.0.1:8000`, reachable only from this machine. To serve it on the public IP, set these in `.env` and run `docker compose --profile dashboard up -d dashboard`:

```bash
DASHBOARD_HOST=0.0.0.0
DASHBOARD_PORT=80
DASHBOARD_URL=http://<public-ip>
```

In production the app only answers requests for the host in `DASHBOARD_URL` (it becomes `APP_URL`; default `http://localhost:8000`), so other addresses get a `400`. Keep it on `localhost` and use an SSH tunnel (`ssh -L 8000:localhost:8000 <user>@<server>`) if it shouldn't be public. The dashboard has no login and serves plain HTTP.

The chart data is also available as JSON at `/api/experience-pay?company=<name>&min_jobs=N` (any `company` value in the table), or `?category=big_tech|ai_labs` for a group.

`.env` needs `DASHBOARD_APP_KEY=base64:<32 random bytes>` alongside `DATABASE_URL`.

**Don't point `laravel migrate` or `cargo test` at Supabase.** The tests reset the database they run against, and the scaffold's queue tables would collide with the scraper's `jobs` table (the scaffold migrations were removed for this reason). Run the tests against a throwaway Postgres:

```bash
docker run -d --rm --name testdb -p 127.0.0.1:55432:5432 -e POSTGRES_PASSWORD=test postgres:17
cd dashboard && DATABASE_URL=postgres://postgres:test@127.0.0.1:55432/postgres cargo test
```

## Settings (environment)

| variable | default | meaning |
|---|---|---|
| `SOURCES` | `apple,google,anthropic,openai,nvidia,amazon,microsoft,netflix,xai,cohere,mistral,thinking_machines,reflection` | sources to run, in order |
| `MAX_PAGES` | `0` (all) | per source, in pages of 20 jobs |
| `CONCURRENCY` | `4` | parallel requests |
| `REQUEST_DELAY_MS` | `250` | pause before each job request |
| `SCRAPE_INTERVAL_HOURS` | `0` (run once) | rescrape on a loop inside the container |
| `APPLE_LOCATIONS` | `postLocation-USA` | Apple location filter |
| `GOOGLE_COUNTRIES` | `US` | ISO country codes to keep from Google (empty = all) |
| `COUNTRIES` | `US` | ISO country codes to keep from the other sources (empty = all); a job is kept if any of its locations is in one. Amazon and xAI list only US roles here and are skipped when `US` isn't listed |
| `DATABASE_URL` | (required, from `.env`) | Postgres connection string |
| `DASHBOARD_APP_KEY` | (required for the dashboard) | Laravel app key |
| `DASHBOARD_HOST` / `DASHBOARD_PORT` | `127.0.0.1` / `8000` | where the dashboard listens |
| `DASHBOARD_URL` | `http://localhost:8000` | the address people browse to (requests for other hosts get a 400) |

## Adding a company

Add `src/sources/<company>.rs` with a `scrape(&Config, &PgPool)` function that builds `Job`s, register it in the `sources` module and the `match` in `main.rs`, and add the name to `SOURCES`.
