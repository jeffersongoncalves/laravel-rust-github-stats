//! Self-hosted GitHub stat cards for Laravel for Rust: profile stats, top languages, contribution
//! streak, trophies and a block-based metrics card, rendered as themed SVG from the GitHub GraphQL
//! API and cached.

mod render;

use std::collections::BTreeMap;
use std::time::Duration;

use laravel::config::{Config, Env};
use laravel::console::{Console, clap};
use laravel::container::{Inject, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::client::{self, PendingRequest};
use laravel::http::middleware::Throttle;
use laravel::http::{Json, Request, Response};
use laravel::time::civil::Date;
use laravel::time::{Dates, ToSpan};
use laravel::{Error, Result, cache};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use render::Card;

/// Package config, read from `GITHUB_*` env vars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubStatsConfig {
    /// `GITHUB_USERNAME`, default `jeffersongoncalves`. Every route is locked to it.
    pub username: String,
    /// `GITHUB_TOKEN`: a personal access token with `read:user` (`repo` for private stats).
    pub token: Option<String>,
    /// `GITHUB_STATS_DATA_TTL` (seconds): how long the GitHub data stays cached, default 4 hours.
    pub data_ttl: Duration,
    /// `GITHUB_STATS_SVG_TTL` (seconds): how long each rendered card stays cached, default 1 hour.
    pub svg_ttl: Duration,
    /// `GITHUB_STATS_RETRY_TIMES`: attempts on 5xx and connection errors, default 3. 4xx fails fast.
    pub retry_times: u32,
    /// `GITHUB_STATS_RETRY_SLEEP` (milliseconds) between attempts, default 2000.
    pub retry_sleep: Duration,
    pub graphql_url: String,
    /// `GITHUB_STATS_THEME`, default `tokyonight`.
    pub theme: String,
    /// Default of the `hide_border` query parameter.
    pub hide_border: bool,
    /// How many languages the cards show, default 8.
    pub langs_count: usize,
    /// `GITHUB_STATS_ROUTE_PREFIX`, default `api`: `/api/stats`, `/api/streak`...
    pub route_prefix: String,
}

impl Default for GitHubStatsConfig {
    fn default() -> Self {
        Self {
            username: "jeffersongoncalves".into(),
            token: None,
            data_ttl: Duration::from_secs(14_400),
            svg_ttl: Duration::from_secs(3600),
            retry_times: 3,
            retry_sleep: Duration::from_millis(2000),
            graphql_url: "https://api.github.com/graphql".into(),
            theme: "tokyonight".into(),
            hide_border: false,
            langs_count: 8,
            route_prefix: "api".into(),
        }
    }
}

/// Profile totals. `total_commits` counts every year since the account was created, private
/// (restricted) contributions included.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub name: String,
    pub total_stars: u64,
    pub total_commits: u64,
    pub total_prs: u64,
    pub total_issues: u64,
    pub total_reviews: u64,
    pub followers: u64,
    pub total_repos: u64,
}

/// One language summed over the owned repositories. `color` is hex without `#`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Language {
    pub name: String,
    pub color: String,
    pub size: u64,
    pub percentage: f64,
}

/// One day of the contribution calendar (`YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    pub date: String,
    #[serde(rename = "contributionCount")]
    pub count: u64,
}

/// The all-time contribution streak.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Streak {
    pub current_streak: u64,
    pub longest_streak: u64,
    pub total_contributions: u64,
    pub current_streak_start: Option<String>,
    pub current_streak_end: Option<String>,
    pub longest_streak_start: Option<String>,
    pub longest_streak_end: Option<String>,
    pub created_at: Option<String>,
}

/// A ranked achievement. `level` is `S`, `A`, `B`, `C`, `D` or `none`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trophy {
    pub name: String,
    pub icon: String,
    pub level: String,
    pub value: u64,
    /// Rank and minimum value, best first.
    pub thresholds: Vec<(String, u64)>,
}

/// One point of an activity chart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub date: Option<String>,
    pub label: String,
    pub count: u64,
}

/// Last-year activity: `monthly` holds the last 10 months, `daily` the last 31 days.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub total: u64,
    pub active_days: u64,
    pub monthly: Vec<Point>,
    pub daily: Vec<Point>,
}

const USER_QUERY: &str = "query ($login: String!, $cursor: String) { user(login: $login) { name login avatarUrl createdAt followers { totalCount } following { totalCount } repositories(first: 100, ownerAffiliations: OWNER, orderBy: { field: STARGAZERS, direction: DESC }, after: $cursor) { totalCount nodes { name stargazerCount forkCount primaryLanguage { name color } languages(first: 10, orderBy: { field: SIZE, direction: DESC }) { edges { size node { name color } } } } pageInfo { hasNextPage endCursor } } contributionsCollection { totalCommitContributions totalIssueContributions totalPullRequestContributions totalPullRequestReviewContributions restrictedContributionsCount contributionCalendar { totalContributions weeks { contributionDays { contributionCount date } } } } } }";

const COMMITS_QUERY: &str = "query ($login: String!, $from: DateTime!, $to: DateTime!) { user(login: $login) { contributionsCollection(from: $from, to: $to) { totalCommitContributions restrictedContributionsCount } } }";

const CONTRIBUTIONS_QUERY: &str = "query ($login: String!, $from: DateTime!, $to: DateTime!) { user(login: $login) { contributionsCollection(from: $from, to: $to) { restrictedContributionsCount contributionCalendar { totalContributions weeks { contributionDays { contributionCount date } } } } } }";

const SVG_INDEX_KEY: &str = "github:svg:keys";
const DATA_KEYS: [&str; 5] = [
    "github:user_stats",
    "github:languages",
    "github:streak",
    "github:trophies",
    "github:activity",
];

/// The stats service. Resolve it with `Inject<GitHubStats>`.
#[derive(Debug, Clone, Default)]
pub struct GitHubStats {
    config: GitHubStatsConfig,
}

/// The user payload, fetched once per request or refresh.
struct User {
    name: String,
    created_at: String,
    followers: u64,
    total_repos: u64,
    repos: Vec<Value>,
    contributions: Value,
}

/// Memoizes the user payload, so the builders that need it fetch it once on a cold cache.
pub(crate) struct Loader<'a> {
    gh: &'a GitHubStats,
    user: Option<User>,
}

fn n(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

fn days_of(collection: &Value) -> impl Iterator<Item = Day> + '_ {
    collection["contributionCalendar"]["weeks"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|week| week["contributionDays"].as_array().into_iter().flatten())
        .filter_map(|day| serde_json::from_value(day.clone()).ok())
}

impl Loader<'_> {
    /// POSTs a query, retrying 5xx and connection errors only. A failed status comes back as the
    /// response, a connection error as `Err`.
    async fn graphql(&self, query: &str, variables: Value) -> Result<client::Response> {
        let cfg = &self.gh.config;
        let mut request = PendingRequest::new()
            .accept_json()
            .retry(cfg.retry_times.max(1), cfg.retry_sleep)
            .retry_when(|error, _| match error {
                client::Error::Status(response) => response.server_error(),
                client::Error::Connection(_) => true,
                _ => false,
            });
        if let Some(token) = cfg.token.as_deref() {
            request = request.token(token);
        }
        match request
            .post(&cfg.graphql_url)
            .json(json!({ "query": query, "variables": variables }))
            .send()
            .await
        {
            Ok(response) => Ok(response),
            Err(client::Error::Status(response)) => Ok(*response),
            Err(error) => Err(Error::msg(format!("GitHub API request failed: {error}"))),
        }
    }

    async fn user(&mut self) -> Result<&User> {
        if self.user.is_none() {
            let mut first: Option<Value> = None;
            let mut repos = Vec::new();
            let mut cursor = Value::Null;
            loop {
                let login = &self.gh.config.username;
                let response = self
                    .graphql(USER_QUERY, json!({ "login": login, "cursor": cursor }))
                    .await?;
                if response.failed() {
                    return Err(Error::msg(format!(
                        "GitHub API request failed: {}",
                        response.status().as_u16()
                    )));
                }
                let body: Value = response.json().unwrap_or(Value::Null);
                let user = &body["data"]["user"];
                if !user.is_object() {
                    return Err(Error::msg("GitHub user not found or API error"));
                }
                repos.extend(
                    user["repositories"]["nodes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                let page = &user["repositories"]["pageInfo"];
                let next = page["endCursor"].as_str().filter(|c| !c.is_empty());
                let more = page["hasNextPage"].as_bool() == Some(true) && next.is_some();
                cursor = json!(next);
                if first.is_none() {
                    first = Some(user.clone());
                }
                if !more {
                    break;
                }
            }
            let u = first.unwrap_or_default();
            self.user = Some(User {
                name: u["name"]
                    .as_str()
                    .or(u["login"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                created_at: u["createdAt"].as_str().unwrap_or_default().to_owned(),
                followers: n(&u["followers"]["totalCount"]),
                total_repos: n(&u["repositories"]["totalCount"]),
                repos,
                contributions: u["contributionsCollection"].clone(),
            });
        }
        Ok(self.user.as_ref().expect("just loaded"))
    }

    /// Walks every calendar year from the account creation to now, one call each
    /// (`contributionsCollection` spans a year at most). A 5xx stops the walk (retries are
    /// spent), other failures skip the year.
    async fn years(
        &self,
        created_at: &str,
        query: &str,
        mut each: impl FnMut(&Value),
    ) -> Result<()> {
        let now = laravel::time::today().year();
        let start = created_at
            .get(..4)
            .and_then(|y| y.parse::<i16>().ok())
            .unwrap_or(now);
        for year in start..=now {
            let response = self
                .graphql(
                    query,
                    json!({
                        "login": self.gh.config.username,
                        "from": format!("{year}-01-01T00:00:00Z"),
                        "to": format!("{year}-12-31T23:59:59Z"),
                    }),
                )
                .await?;
            if response.failed() {
                if response.server_error() {
                    break;
                }
                continue;
            }
            let body: Value = response.json().unwrap_or(Value::Null);
            let collection = &body["data"]["user"]["contributionsCollection"];
            if collection.is_object() {
                each(collection);
            }
        }
        Ok(())
    }

    pub(crate) async fn stats(&mut self) -> Result<Stats> {
        let ttl = self.gh.config.data_ttl;
        cache::remember("github:user_stats", ttl, || async {
            let created_at = self.user().await?.created_at.clone();
            let mut commits = 0;
            self.years(&created_at, COMMITS_QUERY, |c| {
                commits +=
                    n(&c["totalCommitContributions"]) + n(&c["restrictedContributionsCount"]);
            })
            .await?;
            let u = self.user().await?;
            let c = &u.contributions;
            Ok(Stats {
                name: u.name.clone(),
                total_stars: u.repos.iter().map(|r| n(&r["stargazerCount"])).sum(),
                total_commits: if commits > 0 {
                    commits
                } else {
                    n(&c["totalCommitContributions"])
                },
                total_prs: n(&c["totalPullRequestContributions"]),
                total_issues: n(&c["totalIssueContributions"]),
                total_reviews: n(&c["totalPullRequestReviewContributions"]),
                followers: u.followers,
                total_repos: u.total_repos,
            })
        })
        .await
    }

    pub(crate) async fn languages(&mut self) -> Result<Vec<Language>> {
        let ttl = self.gh.config.data_ttl;
        let count = self.gh.config.langs_count;
        cache::remember("github:languages", ttl, || async {
            let mut langs: Vec<Language> = Vec::new();
            for edge in self
                .user()
                .await?
                .repos
                .iter()
                .flat_map(|r| r["languages"]["edges"].as_array().into_iter().flatten())
            {
                let name = edge["node"]["name"].as_str().unwrap_or_default();
                let i = match langs.iter().position(|l| l.name == name) {
                    Some(i) => i,
                    None => {
                        let color = edge["node"]["color"].as_str().unwrap_or("8b8b8b");
                        langs.push(Language {
                            name: name.to_owned(),
                            color: color.trim_start_matches('#').to_owned(),
                            size: 0,
                            percentage: 0.0,
                        });
                        langs.len() - 1
                    }
                };
                langs[i].size += n(&edge["size"]);
            }
            langs.sort_by_key(|l| std::cmp::Reverse(l.size));
            langs.truncate(count);
            Ok(with_percentages(langs))
        })
        .await
    }

    pub(crate) async fn streak(&mut self) -> Result<Streak> {
        let ttl = self.gh.config.data_ttl;
        cache::remember("github:streak", ttl, || async {
            let created_at = self.user().await?.created_at.clone();
            let mut by_date = BTreeMap::new();
            let mut total = 0;
            self.years(&created_at, CONTRIBUTIONS_QUERY, |c| {
                total += n(&c["contributionCalendar"]["totalContributions"])
                    + n(&c["restrictedContributionsCount"]);
                for day in days_of(c) {
                    by_date.insert(day.date.clone(), day);
                }
            })
            .await?;
            let days: Vec<Day> = by_date.into_values().collect();
            let mut streak = calculate_streak(&days, laravel::time::today());
            streak.total_contributions = total;
            streak.created_at = Some(created_at).filter(|c| !c.is_empty());
            Ok(streak)
        })
        .await
    }

    pub(crate) async fn trophies(&mut self) -> Result<Vec<Trophy>> {
        let ttl = self.gh.config.data_ttl;
        cache::remember("github:trophies", ttl, || async {
            let s = self.stats().await?;
            let activity = [500, 200, 50, 10, 1];
            let defs = [
                ("Stars", "star", s.total_stars, [1000, 500, 100, 10, 1]),
                (
                    "Commits",
                    "commit",
                    s.total_commits,
                    [5000, 2000, 500, 100, 1],
                ),
                ("Pull Requests", "pr", s.total_prs, activity),
                ("Issues", "issue", s.total_issues, activity),
                ("Repos", "repo", s.total_repos, [100, 50, 20, 5, 1]),
                (
                    "Followers",
                    "followers",
                    s.followers,
                    [1000, 500, 100, 10, 1],
                ),
                ("Reviews", "review", s.total_reviews, activity),
            ];
            Ok(defs
                .into_iter()
                .map(|(name, icon, value, mins)| {
                    let thresholds: Vec<(String, u64)> = ["S", "A", "B", "C", "D"]
                        .into_iter()
                        .zip(mins)
                        .map(|(rank, min)| (rank.to_owned(), min))
                        .collect();
                    let level = thresholds
                        .iter()
                        .find(|(_, min)| value >= *min)
                        .map_or("none", |(rank, _)| rank.as_str())
                        .to_owned();
                    Trophy {
                        name: name.into(),
                        icon: icon.into(),
                        level,
                        value,
                        thresholds,
                    }
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn activity(&mut self) -> Result<Activity> {
        let ttl = self.gh.config.data_ttl;
        cache::remember("github:activity", ttl, || async {
            let counts: BTreeMap<String, u64> = days_of(&self.user().await?.contributions)
                .map(|d| (d.date, d.count))
                .collect();
            let mut a = Activity::default();
            for (date, &count) in &counts {
                a.total += count;
                a.active_days += u64::from(count != 0);
                let label = format_date(date, "%b '%y");
                match a.monthly.last_mut() {
                    Some(last) if last.label == label => last.count += count,
                    _ => a.monthly.push(Point {
                        date: None,
                        label,
                        count,
                    }),
                }
            }
            a.monthly.drain(..a.monthly.len().saturating_sub(10));
            a.daily = counts
                .iter()
                .skip(counts.len().saturating_sub(31))
                .map(|(date, &count)| Point {
                    date: Some(date.clone()),
                    label: format_date(date, "%-d"),
                    count,
                })
                .collect();
            Ok(a)
        })
        .await
    }
}

/// Formats a GitHub date or datetime with a strftime pattern; unparsable values come back as is.
pub(crate) fn format_date(value: &str, pattern: &str) -> String {
    value
        .get(..10)
        .and_then(|d| d.parse::<Date>().ok())
        .map_or_else(|| value.to_owned(), |d| d.strftime(pattern).to_string())
}

/// Sets each language's share of the total size, rounded to one decimal.
#[must_use]
pub fn with_percentages(mut langs: Vec<Language>) -> Vec<Language> {
    let total: u64 = langs.iter().map(|l| l.size).sum();
    for lang in &mut langs {
        lang.percentage = if total > 0 {
            (lang.size as f64 / total as f64 * 1000.0).round() / 10.0
        } else {
            0.0
        };
    }
    langs
}

/// The longest run of days with contributions, and the current one, which counts back from
/// `today`, or from yesterday when today has none yet.
#[must_use]
pub fn calculate_streak(days: &[Day], today: Date) -> Streak {
    let mut days = days.to_vec();
    days.sort_by(|a, b| a.date.cmp(&b.date));
    let mut s = Streak::default();
    let (mut run, mut run_start) = (0, String::new());
    for d in &days {
        s.total_contributions += d.count;
        if d.count == 0 {
            run = 0;
            continue;
        }
        if run == 0 {
            run_start.clone_from(&d.date);
        }
        run += 1;
        if run > s.longest_streak {
            s.longest_streak = run;
            s.longest_streak_start = Some(run_start.clone());
            s.longest_streak_end = Some(d.date.clone());
        }
    }
    let today = today.to_string();
    for d in days.iter().rev().filter(|d| d.date <= today) {
        if s.current_streak == 0 {
            if d.count > 0 {
                s.current_streak = 1;
                s.current_streak_start = Some(d.date.clone());
                s.current_streak_end = Some(d.date.clone());
                continue;
            }
            if d.date == today {
                continue;
            }
            break;
        }
        if d.count == 0 {
            break;
        }
        s.current_streak += 1;
        s.current_streak_start = Some(d.date.clone());
    }
    s
}

/// The weighted developer rating: `S`, `A+`, `A`, `A-`, `B+`, `B`, `B-`, `C+` or `C`.
#[must_use]
pub fn rank(s: &Stats) -> &'static str {
    // Weights 0.3/0.25/0.15/0.1/0.1/0.1 scaled by 20 to stay in integer math.
    let score = s.total_commits * 6
        + s.total_prs * 5
        + s.total_issues * 3
        + s.total_reviews * 2
        + s.total_stars * 2
        + s.followers * 2;
    [
        ("S", 1000),
        ("A+", 500),
        ("A", 300),
        ("A-", 200),
        ("B+", 150),
        ("B", 100),
        ("B-", 50),
        ("C+", 25),
    ]
    .into_iter()
    .find(|(_, min)| score > min * 20)
    .map_or("C", |(rank, _)| rank)
}

impl GitHubStats {
    #[must_use]
    pub fn new(config: GitHubStatsConfig) -> Self {
        Self { config }
    }

    #[must_use]
    pub fn config(&self) -> &GitHubStatsConfig {
        &self.config
    }

    fn loader(&self) -> Loader<'_> {
        Loader {
            gh: self,
            user: None,
        }
    }

    /// The cached profile totals.
    ///
    /// # Errors
    ///
    /// GitHub failure status, unknown user, connection or cache error. Nothing is cached then.
    pub async fn stats(&self) -> Result<Stats> {
        self.loader().stats().await
    }

    /// The cached top languages, largest first.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn languages(&self) -> Result<Vec<Language>> {
        self.loader().languages().await
    }

    /// The cached all-time contribution streak.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn streak(&self) -> Result<Streak> {
        self.loader().streak().await
    }

    /// The cached trophies.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn trophies(&self) -> Result<Vec<Trophy>> {
        self.loader().trophies().await
    }

    /// The cached last-year activity.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn activity(&self) -> Result<Activity> {
        self.loader().activity().await
    }

    /// Renders a card for a query string (`theme=dark&hide_border=1`), cached per card and query.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn card(&self, card: Card, query: &str) -> Result<String> {
        let view = render::View::new(self, query);
        let key = format!(
            "github:svg:{}:{:x}",
            card.key(),
            md5::compute(view.cache_key())
        );
        let mut keys: Vec<String> = cache::get(SVG_INDEX_KEY).await?.unwrap_or_default();
        if !keys.contains(&key) {
            keys.push(key.clone());
            let ttl = self.config.data_ttl.max(self.config.svg_ttl);
            cache::put(SVG_INDEX_KEY, &keys, ttl).await?;
        }
        let mut loader = self.loader();
        cache::remember(&key, self.config.svg_ttl, || async {
            render::render(card, &mut loader, &view).await
        })
        .await
    }

    /// Drops the data and every rendered card, fetches everything again and records the time the
    /// health route reports.
    ///
    /// # Errors
    ///
    /// As [`Self::stats`].
    pub async fn refresh(&self) -> Result<()> {
        let keys: Vec<String> = cache::get(SVG_INDEX_KEY).await?.unwrap_or_default();
        for key in keys
            .iter()
            .map(String::as_str)
            .chain([SVG_INDEX_KEY])
            .chain(DATA_KEYS)
        {
            cache::forget(key).await?;
        }
        let mut loader = self.loader();
        loader.stats().await?;
        loader.languages().await?;
        loader.streak().await?;
        loader.trophies().await?;
        loader.activity().await?;
        let now = laravel::now().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
        cache::put("github:last_refresh", now, self.config.data_ttl).await
    }

    /// 403 when a `username` query parameter names someone else: the service is private.
    fn lock_username(&self, request: &Request) -> Result<()> {
        match render::query_pairs(request.uri().query().unwrap_or_default())
            .into_iter()
            .rfind(|(k, _)| k == "username")
        {
            Some((_, user)) if user != self.config.username => {
                Err(laravel::abort_with(403, "This service is private."))
            }
            _ => Ok(()),
        }
    }

    async fn serve(&self, request: &Request, card: Card) -> Result<Response> {
        self.lock_username(request)?;
        let svg = self
            .card(card, request.uri().query().unwrap_or_default())
            .await?;
        let etag = format!("\"{:x}\"", md5::compute(&svg));
        let expires = laravel::now()
            .plus(1.hours())
            .strftime("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        Ok(Response::new(svg).with_headers([
            ("content-type", "image/svg+xml; charset=utf-8"),
            ("cache-control", "public, max-age=3600, s-maxage=3600"),
            ("etag", etag.as_str()),
            ("expires", expires.as_str()),
        ]))
    }
}

macro_rules! card_routes {
    ($($(#[$doc:meta])* $fn:ident => $card:expr;)*) => {$(
        $(#[$doc])*
        ///
        /// # Errors
        ///
        /// 403 for another `username`, 500 when GitHub fails.
        pub async fn $fn(gh: Inject<GitHubStats>, request: Request) -> Result<Response> {
            gh.serve(&request, $card).await
        }
    )*};
}

card_routes! {
    /// `GET /api/stats`.
    stats => Card::Stats;
    /// `GET /api/top-langs`.
    top_langs => Card::TopLangs;
    /// `GET /api/streak`.
    streak => Card::Streak;
    /// `GET /api/trophies`.
    trophies => Card::Trophies;
    /// `GET /api/metrics`.
    metrics => Card::Metrics;
    /// `GET /api/dev-score`.
    dev_score => Card::DevScore;
    /// `GET /api/monthly-chart`.
    monthly_chart => Card::MonthlyChart;
    /// `GET /api/activity-graph`.
    activity_graph => Card::ActivityGraph;
}

/// `GET /api/health`: cache `warm`/`cold`, last refresh and username.
///
/// # Errors
///
/// 403 for another `username`, or a cache error.
pub async fn health(gh: Inject<GitHubStats>, request: Request) -> Result<Json<Value>> {
    gh.lock_username(&request)?;
    let warm = cache::has("github:user_stats").await?;
    let last: Option<String> = cache::get("github:last_refresh").await?;
    Ok(Json(json!({
        "status": "ok",
        "cache": if warm { "warm" } else { "cold" },
        "last_update": last.unwrap_or_else(|| "never".into()),
        "username": gh.config.username,
    })))
}

/// `github:refresh`.
#[derive(clap::Parser)]
#[command(
    name = "github:refresh",
    about = "Refresh the GitHub stats cache by fetching fresh data from the GitHub API"
)]
pub struct RefreshCommand;

#[laravel::console::command]
impl RefreshCommand {
    async fn handle(self, console: &mut Console, gh: Inject<GitHubStats>) -> Result<()> {
        console.info("Refreshing GitHub stats cache...");
        gh.refresh()
            .await
            .map_err(|e| Error::msg(format!("Failed to refresh GitHub stats: {e}")))?;
        console.info("GitHub stats cache refreshed successfully.");
        Ok(())
    }
}

/// Reads `GITHUB_*` env vars, registers [`GitHubStats`], the throttled card routes and the
/// `github:refresh` command.
pub struct GitHubStatsServiceProvider;

impl ServiceProvider for GitHubStatsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        let d = GitHubStatsConfig::default();
        let filled = |key: &str| env.get::<String>(key).filter(|v| !v.is_empty());
        config.set(GitHubStatsConfig {
            username: filled("GITHUB_USERNAME").unwrap_or(d.username.clone()),
            token: filled("GITHUB_TOKEN"),
            data_ttl: env
                .get::<u64>("GITHUB_STATS_DATA_TTL")
                .map_or(d.data_ttl, Duration::from_secs),
            svg_ttl: env
                .get::<u64>("GITHUB_STATS_SVG_TTL")
                .map_or(d.svg_ttl, Duration::from_secs),
            retry_times: env.get("GITHUB_STATS_RETRY_TIMES").unwrap_or(d.retry_times),
            retry_sleep: env
                .get::<u64>("GITHUB_STATS_RETRY_SLEEP")
                .map_or(d.retry_sleep, Duration::from_millis),
            theme: filled("GITHUB_STATS_THEME").unwrap_or(d.theme.clone()),
            route_prefix: env
                .get("GITHUB_STATS_ROUTE_PREFIX")
                .unwrap_or(d.route_prefix.clone()),
            ..d
        });
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<GitHubStatsConfig>().clone();
        let prefix = format!("/{}", config.route_prefix.trim_matches('/'));
        app.instance(GitHubStats::new(config));
        app.routing().routes(move |route| {
            route
                .prefix(&prefix)
                .middleware(Throttle::per_minute(60).bucket("github-stats"))
                .group(|route| {
                    route.get("/stats", stats);
                    route.get("/top-langs", top_langs);
                    route.get("/streak", streak);
                    route.get("/trophies", trophies);
                    route.get("/metrics", metrics);
                    route.get("/dev-score", dev_score);
                    route.get("/monthly-chart", monthly_chart);
                    route.get("/activity-graph", activity_graph);
                    route.get("/health", health);
                });
        });
        app.commands().add::<RefreshCommand>();
    }
}
