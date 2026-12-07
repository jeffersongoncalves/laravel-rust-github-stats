![Laravel Rust GitHub Stats](banners/laravel-rust-github-stats.png)

# Laravel Rust GitHub Stats

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-github-stats?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-github-stats/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-github-stats/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-github-stats/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-github-stats?style=flat-square)](LICENSE.md)

Self-hosted GitHub stat cards for [Laravel for Rust](https://laravel.com/rust): profile stats, top languages, contribution streak, trophies and a block-based metrics card, rendered as themed SVG from the GitHub GraphQL API and cached. Embed them in a profile README without depending on a public card service. Built on the framework's HTTP client and cache — `laravel::http::client::fake()` works in your tests.

Rust port of [jeffersongoncalves/laravel-github-stats](https://github.com/jeffersongoncalves/laravel-github-stats).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
laravel-rust-github-stats = { git = "https://github.com/jeffersongoncalves/laravel-rust-github-stats" }
```

```rust
Application::configure()
    .with_providers(|providers| {
        providers.add(laravel_rust_github_stats::GitHubStatsServiceProvider);
    })
```

## Configuration

| Env | Default | |
|---|---|---|
| `GITHUB_USERNAME` | `jeffersongoncalves` | The only user served: a `?username=` naming anyone else gets a 403 |
| `GITHUB_TOKEN` | — | Personal access token with `read:user` (`repo` to count private repos) |
| `GITHUB_STATS_DATA_TTL` | `14400` | Seconds the GitHub data stays cached |
| `GITHUB_STATS_SVG_TTL` | `3600` | Seconds each rendered card stays cached |
| `GITHUB_STATS_RETRY_TIMES` | `3` | Attempts on 5xx and connection errors (4xx fails fast) |
| `GITHUB_STATS_RETRY_SLEEP` | `2000` | Milliseconds between attempts |
| `GITHUB_STATS_THEME` | `tokyonight` | Default theme |
| `GITHUB_STATS_ROUTE_PREFIX` | `api` | Route prefix |

The cache is the app's default store (`CACHE_STORE`). `GitHubStatsConfig` also holds `langs_count` (8), `hide_border` and `graphql_url`; build `GitHubStats::new(config)` to use them without the env.

## Usage

Routes, throttled to 60 requests per minute per IP:

| Route | Card | Query parameters |
|---|---|---|
| `GET /api/stats` | Stars, commits, PRs, issues, followers | |
| `GET /api/top-langs` | Most used languages | |
| `GET /api/streak` | Total contributions, current and longest streak | |
| `GET /api/trophies` | Ranked trophies (S to D) | `column` (1-10), `no_frame`, `no_bg` |
| `GET /api/metrics` | Profile, developer score, monthly chart, stats with rating, languages, activity graph | `profile`, `devscore`, `header`, `stats`, `languages`, `graph` (`false` hides a block), `hide_langs=php,blade` |
| `GET /api/dev-score` | Developer score block | |
| `GET /api/monthly-chart` | Monthly contributions block | |
| `GET /api/activity-graph` | Daily contributions block | |
| `GET /api/health` | JSON: cache `warm`/`cold`, last refresh, username | |

Every card takes `theme` (`tokyonight`, `dark`, `radical`, `merko`, `gruvbox`, `onedark`), `hide_border`, and hex overrides `bg_color`, `title_color`, `text_color`, `icon_color`, `border_color` (invalid values are ignored).

```markdown
![Stats](https://stats.example.com/api/stats?theme=dark)
![Metrics](https://stats.example.com/api/metrics?hide_langs=html,css)
```

Schedule `github:refresh` to drop the cache and fetch everything again (`app.schedule()` in your provider, or cron `github:refresh`).

The data is also available in code:

```rust
use laravel::container::Inject;
use laravel_rust_github_stats::{Card, GitHubStats, calculate_streak, rank};

async fn profile(gh: Inject<GitHubStats>) -> laravel::Result<String> {
    let stats = gh.stats().await?;         // name, total_stars, total_commits (all-time)...
    let langs = gh.languages().await?;     // largest first, with percentage
    let streak = gh.streak().await?;
    let trophies = gh.trophies().await?;
    let activity = gh.activity().await?;   // last 10 months, last 31 days
    let svg = gh.card(Card::Streak, "theme=dark").await?;
    Ok(format!("{} is rated {}", stats.name, rank(&stats)))
}
```

`calculate_streak(&days, today)`, `rank(&stats)` and `with_percentages(langs)` are public, and so are the route handlers (`stats`, `top_langs`, `streak`, `trophies`, `metrics`, `dev_score`, `monthly_chart`, `activity_graph`, `health`).

## Errors

Every method returns `laravel::Result` with the GitHub failure status, "GitHub user not found or API error" (null user) or the connection error, and the card routes answer 500. Nothing is cached on failure. GitHub values (names, languages, colors) are HTML-escaped in the SVG; query values only reach it as validated hex colors or numbers.

Differences from the PHP package: the cards are rendered in Rust (no publishable Blade views), the unused `rest_url` and `show_icons` settings and the extra route `middleware` option are gone (the routes always get the throttle), the username lock is a check inside the handlers rather than a named middleware, and dates follow the app's clock.

## Testing

```bash
cargo test
```

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
