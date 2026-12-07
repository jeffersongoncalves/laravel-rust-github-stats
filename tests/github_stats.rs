use laravel::Application;
use laravel::config::Env;
use laravel::http::client::{self, Request};
use laravel::testing::{MakesConsoleRequests, MakesHttpRequests};
use laravel::time::civil::date;
use laravel_rust_github_stats::{
    Card, Day, GitHubStats, GitHubStatsConfig, GitHubStatsServiceProvider, Stats, calculate_streak,
    rank,
};
use serde_json::{Value, json};

fn day(date: &str, count: u64) -> Day {
    Day {
        date: date.into(),
        count,
    }
}

#[test]
fn streak_counts_back_from_today_or_yesterday() {
    let days = [
        day("2026-01-01", 1),
        day("2026-01-02", 2),
        day("2026-01-03", 3),
        day("2026-01-04", 0),
        day("2026-01-05", 1),
        day("2026-01-06", 4),
        day("2026-01-07", 0),
    ];
    let s = calculate_streak(&days, date(2026, 1, 7));
    assert_eq!((s.current_streak, s.longest_streak), (2, 3));
    assert_eq!(s.total_contributions, 11);
    assert_eq!(s.current_streak_start.as_deref(), Some("2026-01-05"));
    assert_eq!(s.longest_streak_end.as_deref(), Some("2026-01-03"));

    let broken = calculate_streak(&days, date(2026, 1, 8));
    assert_eq!(broken.current_streak, 0, "yesterday had none");
    assert_eq!(calculate_streak(&[], date(2026, 1, 1)).longest_streak, 0);
}

#[test]
fn rank_weights_the_totals() {
    assert_eq!(rank(&Stats::default()), "C");
    let s = Stats {
        total_commits: 5000,
        ..Stats::default()
    };
    assert_eq!(rank(&s), "S"); // 30000 > 20000
    let s = Stats {
        total_commits: 600,
        total_prs: 100,
        ..Stats::default()
    };
    assert_eq!(rank(&s), "A-"); // 4100 > 200 * 20
}

/// GitHub's GraphQL API: two repo pages, one yearly answer per contributions query.
fn github(request: &Request) -> client::FakeResponse {
    let body: Value = request.json().unwrap();
    let query = body["query"].as_str().unwrap();
    let data = if query.contains("$cursor") {
        let second = body["variables"]["cursor"] == "page-2";
        let nodes = if second {
            json!([{ "stargazerCount": 5, "languages": { "edges": [
                { "size": 100, "node": { "name": "PHP", "color": "#4F5D95" } },
                { "size": 50, "node": { "name": "<Script>", "color": null } },
            ] } }])
        } else {
            json!([{ "stargazerCount": 10, "languages": { "edges": [
                { "size": 300, "node": { "name": "PHP", "color": "#4F5D95" } },
                { "size": 100, "node": { "name": "Rust", "color": "#dea584" } },
            ] } }])
        };
        json!({ "user": {
            "name": "Jeff <b>", "login": "jeff", "createdAt": "2024-05-01T10:00:00Z",
            "followers": { "totalCount": 12 },
            "repositories": {
                "totalCount": 2, "nodes": nodes,
                "pageInfo": { "hasNextPage": !second, "endCursor": if second { Value::Null } else { json!("page-2") } },
            },
            "contributionsCollection": {
                "totalCommitContributions": 40, "totalIssueContributions": 3,
                "totalPullRequestContributions": 7, "totalPullRequestReviewContributions": 2,
                "restrictedContributionsCount": 0,
                "contributionCalendar": { "totalContributions": 6, "weeks": [{ "contributionDays": [
                    { "date": "2026-11-29", "contributionCount": 1 },
                    { "date": "2026-11-30", "contributionCount": 0 },
                    { "date": "2026-12-01", "contributionCount": 5 },
                ] }] },
            },
        } })
    } else if query.contains("contributionCalendar") {
        let year = &body["variables"]["from"].as_str().unwrap()[..4];
        json!({ "user": { "contributionsCollection": {
            "restrictedContributionsCount": 1,
            "contributionCalendar": { "totalContributions": 10, "weeks": [{ "contributionDays": [
                { "date": format!("{year}-03-01"), "contributionCount": 2 },
                { "date": format!("{year}-03-02"), "contributionCount": 3 },
                { "date": format!("{year}-03-03"), "contributionCount": 0 },
            ] }] },
        } } })
    } else {
        json!({ "user": { "contributionsCollection": {
            "totalCommitContributions": 100, "restrictedContributionsCount": 5,
        } } })
    };
    client::response().json(json!({ "data": data }))
}

fn env(extra: &[(&str, &str)]) -> Env {
    let mut vars = vec![
        ("CACHE_STORE", "memory"),
        ("GITHUB_USERNAME", "jeff"),
        ("GITHUB_TOKEN", "secret"),
    ];
    vars.extend_from_slice(extra);
    Env::from_iter(vars)
}

fn app() -> Application {
    Application::configure()
        .replace_env(env(&[]))
        .with_providers(|providers| {
            providers.add(GitHubStatsServiceProvider);
        })
        .create()
}

fn years() -> u64 {
    u64::try_from(laravel::time::today().year() - 2023).unwrap()
}

#[tokio::test]
async fn builds_and_caches_the_data() {
    let app = app();
    app.scope(async || {
        let http = client::fake().with("api.github.com/graphql", github);
        let gh = app.resolve::<GitHubStats>().await;

        let stats = gh.stats().await.unwrap();
        assert_eq!(stats.name, "Jeff <b>");
        assert_eq!(stats.total_stars, 15, "both pages");
        assert_eq!(
            stats.total_commits,
            105 * years(),
            "all-time, private included"
        );
        assert_eq!(
            (stats.total_prs, stats.total_issues, stats.total_reviews),
            (7, 3, 2)
        );
        assert_eq!((stats.followers, stats.total_repos), (12, 2));
        let sent = http.sent();
        assert_eq!(sent.len(), 2 + years() as usize);
        assert!(sent[0].has_header("authorization", "Bearer secret"));

        let langs = gh.languages().await.unwrap();
        let summary: Vec<_> = langs
            .iter()
            .map(|l| (l.name.as_str(), l.color.as_str(), l.percentage))
            .collect();
        assert_eq!(
            summary,
            [
                ("PHP", "4F5D95", 72.7),
                ("Rust", "dea584", 18.2),
                ("<Script>", "8b8b8b", 9.1)
            ]
        );

        let trophies = gh.trophies().await.unwrap();
        let levels: Vec<_> = trophies.iter().map(|t| t.level.as_str()).collect();
        assert_eq!(levels, ["C", "C", "D", "D", "D", "C", "D"]);

        let activity = gh.activity().await.unwrap();
        assert_eq!((activity.total, activity.active_days), (6, 2));
        let months: Vec<_> = activity
            .monthly
            .iter()
            .map(|p| (p.label.as_str(), p.count))
            .collect();
        assert_eq!(months, [("Nov '26", 1), ("Dec '26", 5)]);
        assert_eq!(activity.daily.last().unwrap().label, "1");

        let streak = gh.streak().await.unwrap();
        assert_eq!(streak.total_contributions, 11 * years());
        assert_eq!(streak.longest_streak, 2);
        assert_eq!(streak.created_at.as_deref(), Some("2024-05-01T10:00:00Z"));

        let before = http.sent().len();
        gh.stats().await.unwrap();
        gh.languages().await.unwrap();
        assert_eq!(http.sent().len(), before, "served from the cache");
    })
    .await;
}

#[tokio::test]
async fn failures_are_errors_and_only_5xx_retries() {
    let app = app();
    app.scope(async || {
        let gh = GitHubStats::new(GitHubStatsConfig {
            retry_sleep: std::time::Duration::ZERO,
            ..GitHubStatsConfig::default()
        });

        let http = client::fake().with("*", 401);
        let error = gh.stats().await.unwrap_err();
        assert!(error.to_string().contains("401"), "{error}");
        http.assert_sent_count(1);
        drop(http);

        let http = client::fake().with("*", 502);
        assert!(gh.stats().await.is_err());
        http.assert_sent_count(3);
        drop(http);

        let _http = client::fake().with("*", json!({ "data": { "user": null }, "errors": [] }));
        let error = gh.languages().await.unwrap_err();
        assert!(error.to_string().contains("not found"), "{error}");

        let _ok = client::fake().with("*", github);
        assert!(gh.card(Card::Stats, "").await.is_ok(), "nothing was cached");
    })
    .await;
}

#[tokio::test]
async fn serves_themed_cached_svg_cards() {
    let app = app();
    app.scope(async || {
        let http = client::fake().with("api.github.com/graphql", github);

        let response = app
            .get("/api/stats?theme=dark&title_color=ff0000&bg_color=x%22%3E")
            .await;
        response
            .assert_ok()
            .assert_header("content-type", "image/svg+xml; charset=utf-8")
            .assert_header("cache-control", "public, max-age=3600, s-maxage=3600");
        let svg = response.text();
        assert!(svg.starts_with("<?xml"));
        assert!(
            svg.contains("Jeff &lt;b&gt;'s GitHub Stats"),
            "escaped name"
        );
        assert!(svg.contains("fill: #ff0000"), "valid override");
        assert!(svg.contains("fill=\"#0d1117\""), "invalid bg ignored");
        assert!(svg.contains(&format!(">{}</text>", 105 * years())));

        let before = http.sent().len();
        app.get("/api/stats?theme=dark&title_color=ff0000&bg_color=x%22%3E")
            .await
            .assert_ok();
        assert_eq!(http.sent().len(), before);

        let langs = app.get("/api/top-langs").await.text();
        assert!(langs.contains("&lt;Script&gt;") && langs.contains("72.7%"));

        let trophies = app.get("/api/trophies?column=2&no_frame=true").await.text();
        assert!(trophies.contains("width=\"270\""), "2 columns: {trophies}");
        assert!(trophies.contains("stroke=\"none\""));

        let streak = app.get("/api/streak").await.text();
        assert!(streak.contains("May 1, 2024 - Present"));

        let metrics = app
            .get("/api/metrics?hide_langs=php,%3Cscript%3E&profile=false")
            .await
            .text();
        assert!(metrics.contains("Developer Score") && metrics.contains("Contribution Activity"));
        assert!(metrics.contains(">Rust<") && !metrics.contains(">PHP<"));
        assert!(metrics.contains("100.0%"), "shares recomputed");
        assert!(!metrics.contains("class=\"profile\""));

        for path in ["dev-score", "monthly-chart", "activity-graph"] {
            app.get(format!("/api/{path}")).await.assert_ok();
        }
    })
    .await;
}

#[tokio::test]
async fn locks_the_username_and_reports_health() {
    let app = app();
    app.scope(async || {
        let _http = client::fake().with("*", github);
        app.get("/api/stats?username=someone")
            .await
            .assert_status(403);
        app.get("/api/health?username=someone")
            .await
            .assert_status(403);
        app.get("/api/stats?username=jeff").await.assert_ok();

        app.get("/api/health")
            .await
            .assert_ok()
            .assert_json_path("cache", "warm")
            .assert_json_path("last_update", "never")
            .assert_json_path("username", "jeff");

        app.command("github:refresh")
            .await
            .assert_successful()
            .assert_error_output_contains("refreshed successfully");
        let health: Value = serde_json::from_str(&app.get("/api/health").await.text()).unwrap();
        assert_ne!(health["last_update"], "never");
    })
    .await;
}

#[tokio::test]
async fn prefix_comes_from_env() {
    let app = Application::configure()
        .replace_env(env(&[("GITHUB_STATS_ROUTE_PREFIX", "/cards/")]))
        .with_providers(|providers| {
            providers.add(GitHubStatsServiceProvider);
        })
        .create();
    app.scope(async || {
        let _http = client::fake().with("*", github);
        app.get("/cards/health").await.assert_ok();
        app.get("/api/health").await.assert_status(404);
    })
    .await;
}
