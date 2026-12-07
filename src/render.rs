//! The SVG cards. GitHub values (names, languages, colors) are escaped; query values only reach
//! the SVG as validated hex colors or numbers.

use std::collections::HashSet;

use laravel::Result;

use crate::{GitHubStats, Language, Loader, Point, format_date, rank, with_percentages};

/// A card the routes serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    Stats,
    TopLangs,
    Streak,
    Trophies,
    /// Profile, developer score, monthly chart, stats with rating, languages and activity graph.
    Metrics,
    DevScore,
    MonthlyChart,
    ActivityGraph,
}

impl Card {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Stats => "stats",
            Self::TopLangs => "langs",
            Self::Streak => "streak",
            Self::Trophies => "trophies",
            Self::Metrics => "metrics",
            Self::DevScore => "dev-score",
            Self::MonthlyChart => "monthly-chart",
            Self::ActivityGraph => "activity-graph",
        }
    }
}

/// A card palette, hex colors without `#`.
#[derive(Debug, Clone, Default)]
struct Theme {
    bg: String,
    title: String,
    text: String,
    icon: String,
    border: String,
}

fn theme(name: &str) -> Option<Theme> {
    let [bg, title, text, icon, border] = match name {
        "tokyonight" => ["1a1b27", "70a5fd", "38bdae", "bf91f3", "38bdae"],
        "dark" => ["0d1117", "58a6ff", "c9d1d9", "3fb950", "30363d"],
        "radical" => ["141321", "fe428e", "a9fef7", "f8d847", "fe428e"],
        "merko" => ["0a0f0b", "abd200", "68b587", "b7d364", "abd200"],
        "gruvbox" => ["282828", "fabd2f", "ebdbb2", "fe8019", "fabd2f"],
        "onedark" => ["282c34", "e4bf7a", "abb2bf", "98c379", "e4bf7a"],
        _ => return None,
    };
    Some(Theme {
        bg: bg.into(),
        title: title.into(),
        text: text.into(),
        icon: icon.into(),
        border: border.into(),
    })
}

/// The query parameters that change a rendered card, so its cache key.
const SVG_PARAMS: [&str; 17] = [
    "theme",
    "bg_color",
    "title_color",
    "text_color",
    "icon_color",
    "border_color",
    "hide_border",
    "column",
    "no_frame",
    "no_bg",
    "profile",
    "devscore",
    "header",
    "stats",
    "languages",
    "graph",
    "hide_langs",
];

pub(crate) fn query_pairs(query: &str) -> Vec<(String, String)> {
    serde_urlencoded::from_str(query).unwrap_or_default()
}

/// What every card resolves from the query string.
pub(crate) struct View {
    query: Vec<(String, String)>,
    theme: Theme,
    hide_border: bool,
}

impl View {
    pub(crate) fn new(gh: &GitHubStats, query: &str) -> Self {
        let mut view = Self {
            query: query_pairs(query),
            theme: Theme::default(),
            hide_border: false,
        };
        let mut t = view
            .get("theme")
            .and_then(theme)
            .or_else(|| theme(&gh.config().theme))
            .or_else(|| theme("tokyonight"))
            .expect("tokyonight exists");
        for (param, field) in [
            ("bg_color", &mut t.bg),
            ("title_color", &mut t.title),
            ("text_color", &mut t.text),
            ("icon_color", &mut t.icon),
            ("border_color", &mut t.border),
        ] {
            if let Some(v) = view.get(param).filter(|v| is_hex(v)) {
                *field = v.to_owned();
            }
        }
        view.theme = t;
        view.hide_border = view.flag("hide_border", gh.config().hide_border);
        view
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .rfind(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// PHP's `FILTER_VALIDATE_BOOLEAN`: `1`, `true`, `on` and `yes` are true.
    fn flag(&self, name: &str, default: bool) -> bool {
        self.get(name).map_or(default, |v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
    }

    pub(crate) fn cache_key(&self) -> String {
        SVG_PARAMS
            .iter()
            .filter_map(|p| self.get(p).map(|v| format!("{p}={v}&")))
            .collect()
    }

    fn border(&self) -> String {
        if self.hide_border {
            "stroke=\"none\"".into()
        } else {
            format!("stroke=\"#{}\" stroke-opacity=\"1\"", self.theme.border)
        }
    }
}

fn is_hex(v: &str) -> bool {
    (3..=8).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What Blade's `{{ }}` does.
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A coordinate the short way: 12, 12.5, 12.35.
fn num(f: f64) -> String {
    let r = (f * 100.0).round() / 100.0;
    format!("{}", if r == 0.0 { 0.0 } else { r })
}

/// PHP's `number_format($n)`: 1234567 -> 1,234,567.
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// PHP's `(int)` cast: the leading digits, 0 when there are none.
fn leading_int(s: &str) -> i64 {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && c == '-')))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}

fn icon(name: &str) -> &'static str {
    match name {
        "star" => {
            r##"<path fill-rule="evenodd" d="M8 .25a.75.75 0 01.673.418l1.882 3.815 4.21.612a.75.75 0 01.416 1.279l-3.046 2.97.719 4.192a.75.75 0 01-1.088.791L8 12.347l-3.766 1.98a.75.75 0 01-1.088-.79l.72-4.194L.818 6.374a.75.75 0 01.416-1.28l4.21-.611L7.327.668A.75.75 0 018 .25z"/>"##
        }
        "commit" => {
            r##"<path fill-rule="evenodd" d="M11.93 8.5a4.002 4.002 0 01-7.86 0H.75a.75.75 0 010-1.5h3.32a4.002 4.002 0 017.86 0h3.32a.75.75 0 010 1.5h-3.32zm-1.43-.75a2.5 2.5 0 10-5 0 2.5 2.5 0 005 0z"/>"##
        }
        "pr" => {
            r##"<path fill-rule="evenodd" d="M7.177 3.073L9.573.677A.25.25 0 0110 .854v4.792a.25.25 0 01-.427.177L7.177 3.427a.25.25 0 010-.354zM3.75 2.5a.75.75 0 100 1.5.75.75 0 000-1.5zm-2.25.75a2.25 2.25 0 113 2.122v5.256a2.251 2.251 0 11-1.5 0V5.372A2.25 2.25 0 011.5 3.25zM11 2.5h-1V4h1a1 1 0 011 1v5.628a2.251 2.251 0 101.5 0V5A2.5 2.5 0 0011 2.5zm1 10.25a.75.75 0 111.5 0 .75.75 0 01-1.5 0zM3.75 12a.75.75 0 100 1.5.75.75 0 000-1.5z"/>"##
        }
        "issue" => {
            r##"<path d="M8 9.5a1.5 1.5 0 100-3 1.5 1.5 0 000 3z"/><path fill-rule="evenodd" d="M8 0a8 8 0 100 16A8 8 0 008 0zM1.5 8a6.5 6.5 0 1113 0 6.5 6.5 0 01-13 0z"/>"##
        }
        "followers" => {
            r##"<path fill-rule="evenodd" d="M5.5 3.5a2 2 0 100 4 2 2 0 000-4zM2 5.5a3.5 3.5 0 115.898 2.549 5.507 5.507 0 013.034 4.084.75.75 0 11-1.482.235 4.001 4.001 0 00-7.9 0 .75.75 0 01-1.482-.236A5.507 5.507 0 013.102 8.05 3.49 3.49 0 012 5.5zM11 4a.75.75 0 100 1.5 1.5 1.5 0 01.666 2.844.75.75 0 00-.416.672v.352a.75.75 0 00.574.73c1.2.289 2.162 1.2 2.522 2.372a.75.75 0 101.434-.44 5.01 5.01 0 00-2.56-3.012A3 3 0 0011 4z"/>"##
        }
        "activity" => {
            r##"<path d="M6 2c.306 0 .582.187.696.471L10 10.731l1.304-3.26A.751.751 0 0112 7h3.25a.75.75 0 010 1.5h-2.742l-1.812 4.528a.751.751 0 01-1.392 0L6 4.77 4.696 8.03A.75.75 0 014 8.5H.75a.75.75 0 010-1.5h2.742l1.812-4.529A.751.751 0 016 2z"/>"##
        }
        "repo" => {
            r##"<path d="M2 2.5A2.5 2.5 0 014.5 0h8.75a.75.75 0 01.75.75v12.5a.75.75 0 01-.75.75h-2.5a.75.75 0 110-1.5h1.75v-2h-8a1 1 0 00-.714 1.7.75.75 0 01-1.072 1.05A2.495 2.495 0 012 11.5v-9zm10.5-1h-8a1 1 0 00-1 1v6.708A2.486 2.486 0 014.5 9h8V1.5zm-8 11h1.5v-2H4.5a1 1 0 100 2z"/>"##
        }
        "review" => {
            r##"<path d="M1.5 2.75a.25.25 0 01.25-.25h12.5a.25.25 0 01.25.25v8.5a.25.25 0 01-.25.25h-6.5a.75.75 0 00-.53.22L4.5 14.44v-2.19a.75.75 0 00-.75-.75H1.75a.25.25 0 01-.25-.25v-8.5zM1.75 1A1.75 1.75 0 000 2.75v8.5C0 12.216.784 13 1.75 13H3v1.543a1.457 1.457 0 002.487 1.03L8.061 13h6.189A1.75 1.75 0 0016 11.25v-8.5A1.75 1.75 0 0014.25 1H1.75z"/>"##
        }
        _ => "",
    }
}

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

pub(crate) async fn render(card: Card, l: &mut Loader<'_>, v: &View) -> Result<String> {
    match card {
        Card::Stats => stats(l, v).await,
        Card::TopLangs => top_langs(l, v).await,
        Card::Streak => streak(l, v).await,
        Card::Trophies => trophies(l, v).await,
        Card::Metrics => {
            let show = |param: &str, block: &'static str| -> Vec<&'static str> {
                if v.flag(param, true) {
                    vec![block]
                } else {
                    vec![]
                }
            };
            let rows = vec![
                (show("profile", "profile"), 44.0),
                (
                    [
                        show("devscore", "dev-score"),
                        show("header", "monthly-chart"),
                    ]
                    .concat(),
                    178.0,
                ),
                (
                    [
                        show("stats", "general-stats"),
                        show("languages", "languages"),
                    ]
                    .concat(),
                    200.0,
                ),
                (show("graph", "activity-graph"), 180.0),
            ];
            metrics(l, v, 850.0, rows).await
        }
        Card::DevScore => metrics(l, v, 495.0, vec![(vec!["dev-score"], 178.0)]).await,
        Card::MonthlyChart => metrics(l, v, 495.0, vec![(vec!["monthly-chart"], 178.0)]).await,
        Card::ActivityGraph => metrics(l, v, 495.0, vec![(vec!["activity-graph"], 180.0)]).await,
    }
}

async fn stats(l: &mut Loader<'_>, v: &View) -> Result<String> {
    let s = l.stats().await?;
    let t = &v.theme;
    let mut svg = format!(
        r##"{XML}<svg width="495" height="195" viewBox="0 0 495 195" fill="none" xmlns="http://www.w3.org/2000/svg">
  <style>
    .header {{ font: 600 18px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{title}; }}
    .stat-label {{ font: 400 14px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; }}
    .stat-value {{ font: 700 14px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; }}
    .icon {{ fill: #{icon}; }}
    @keyframes fadeIn {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
    .stat-row {{ animation: fadeIn 0.3s ease-in-out forwards; opacity: 0; }}
  </style>
  <rect x="0.5" y="0.5" rx="4.5" width="494" height="194" fill="#{bg}" {border}/>
  <g transform="translate(25, 35)">
    <text class="header">{name}'s GitHub Stats</text>
  </g>
"##,
        title = t.title,
        text = t.text,
        icon = t.icon,
        bg = t.bg,
        border = v.border(),
        name = esc(&s.name),
    );
    let rows = [
        ("Total Stars", s.total_stars, "star"),
        ("Total Commits", s.total_commits, "commit"),
        ("Total PRs", s.total_prs, "pr"),
        ("Total Issues", s.total_issues, "issue"),
        ("Followers", s.followers, "followers"),
    ];
    for (i, (label, value, name)) in rows.into_iter().enumerate() {
        svg.push_str(&format!(
            r##"  <g class="stat-row" style="animation-delay: {delay}ms" transform="translate(25, {y})">
    <svg class="icon" viewBox="0 0 16 16" width="16" height="16" x="0" y="-12">{icon}</svg>
    <text class="stat-label" x="25" y="0">{label}:</text>
    <text class="stat-value" x="220" y="0">{value}</text>
  </g>
"##,
            delay = i * 150,
            y = 60 + i * 25,
            icon = icon(name),
            value = thousands(value),
        ));
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

async fn top_langs(l: &mut Loader<'_>, v: &View) -> Result<String> {
    let langs = l.languages().await?;
    let t = &v.theme;
    let height = 45 + langs.len() * 25 + 40;
    let mut svg = format!(
        r##"{XML}<svg width="350" height="{height}" viewBox="0 0 350 {height}" fill="none" xmlns="http://www.w3.org/2000/svg">
  <style>
    .header {{ font: 600 18px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{title}; }}
    .lang-name {{ font: 400 12px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; }}
    .lang-pct {{ font: 600 12px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; }}
  </style>
  <rect x="0.5" y="0.5" rx="4.5" width="349" height="{rect}" fill="#{bg}" {border}/>
  <g transform="translate(25, 35)">
    <text class="header">Most Used Languages</text>
  </g>
  <g transform="translate(25, 50)">
    <mask id="lang-bar-mask">
      <rect x="0" y="0" width="300" height="8" rx="4" fill="white"/>
    </mask>
    <g mask="url(#lang-bar-mask)">
"##,
        title = t.title,
        text = t.text,
        bg = t.bg,
        rect = height - 1,
        border = v.border(),
    );
    let mut offset = 0.0;
    for lang in &langs {
        svg.push_str(&format!(
            "      <rect x=\"{}\" y=\"0\" width=\"{}\" height=\"8\" fill=\"#{}\"/>\n",
            num(offset),
            num(lang.percentage * 3.0),
            esc(&lang.color),
        ));
        offset += lang.percentage * 3.0;
    }
    svg.push_str("    </g>\n  </g>\n");
    for (i, lang) in langs.iter().enumerate() {
        svg.push_str(&format!(
            r##"  <g transform="translate({x}, {y})">
    <circle cx="5" cy="-4" r="5" fill="#{color}"/>
    <text class="lang-name" x="15" y="0">{name}</text>
    <text class="lang-pct" x="110" y="0">{pct}%</text>
  </g>
"##,
            x = if i % 2 == 1 { 175 } else { 25 },
            y = 75 + i / 2 * 25,
            color = esc(&lang.color),
            name = esc(&lang.name),
            pct = num(lang.percentage),
        ));
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

fn range(start: Option<&String>, end: Option<&String>, empty: &str) -> String {
    match (start, end) {
        (Some(s), Some(e)) => format!(
            "{} - {}",
            format_date(s, "%b %-d, %Y"),
            format_date(e, "%b %-d, %Y")
        ),
        _ => empty.to_owned(),
    }
}

async fn streak(l: &mut Loader<'_>, v: &View) -> Result<String> {
    let s = l.streak().await?;
    let t = &v.theme;
    let total_range = s.created_at.as_ref().map_or(String::new(), |c| {
        format!("{} - Present", format_date(c, "%b %-d, %Y"))
    });
    Ok(format!(
        r##"{XML}<svg width="495" height="195" viewBox="0 0 495 195" fill="none" xmlns="http://www.w3.org/2000/svg">
  <style>
    .stat-title {{ font: 400 12px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; }}
    .stat-value {{ font: 700 28px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{title}; }}
    .stat-value-current {{ font: 700 28px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{icon}; }}
    .stat-date {{ font: 400 10px 'Segoe UI', Ubuntu, Sans-Serif; fill: #{text}; opacity: 0.7; }}
    .divider {{ stroke: #{border_color}; stroke-width: 1; }}
    .fire {{ fill: #{icon}; }}
    .streak-ring {{ fill: none; stroke: #{icon}; stroke-width: 3; stroke-opacity: 0.4; }}
    @keyframes fadeIn {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
    .section-1 {{ animation: fadeIn 0.4s ease forwards; }}
    .section-2 {{ animation: fadeIn 0.4s ease 0.15s forwards; opacity: 0; }}
    .section-3 {{ animation: fadeIn 0.4s ease 0.3s forwards; opacity: 0; }}
  </style>
  <rect x="0.5" y="0.5" rx="4.5" width="494" height="194" fill="#{bg}" {border}/>
  <g transform="translate(82.5, 48)" class="section-1">
    <text class="stat-title" text-anchor="middle" x="0" y="0">Total Contributions</text>
    <text class="stat-value" text-anchor="middle" x="0" y="38">{total}</text>
    <text class="stat-date" text-anchor="middle" x="0" y="56">{total_range}</text>
  </g>
  <line class="divider" x1="165" y1="20" x2="165" y2="175"/>
  <g transform="translate(247.5, 48)" class="section-2">
    <text class="stat-title" text-anchor="middle" x="0" y="0">Current Streak</text>
    <svg class="fire" x="-6" y="8" width="12" height="12" viewBox="0 0 16 16">
      <path d="M7.998 14.5c2.832 0 5-1.98 5-4.5 0-1.463-.68-2.19-1.879-3.383l-.036-.037C9.865 5.343 8.66 4.088 8.198 1.5 6.698 4 6.698 5 5.998 6c-.7 1-2 1.5-2 3.5 0 2.52 1.637 5 4 5z"/>
    </svg>
    <circle class="streak-ring" cx="0" cy="32" r="16"/>
    <text class="stat-value-current" text-anchor="middle" x="0" y="40">{current}</text>
    <text class="stat-date" text-anchor="middle" x="0" y="58">{current_range}</text>
  </g>
  <line class="divider" x1="330" y1="20" x2="330" y2="175"/>
  <g transform="translate(412.5, 48)" class="section-3">
    <text class="stat-title" text-anchor="middle" x="0" y="0">Longest Streak</text>
    <text class="stat-value" text-anchor="middle" x="0" y="38">{longest}</text>
    <text class="stat-date" text-anchor="middle" x="0" y="56">{longest_range}</text>
  </g>
</svg>
"##,
        text = t.text,
        title = t.title,
        icon = t.icon,
        border_color = t.border,
        bg = t.bg,
        border = v.border(),
        total = thousands(s.total_contributions),
        total_range = esc(&total_range),
        current = thousands(s.current_streak),
        current_range = range(
            s.current_streak_start.as_ref(),
            s.current_streak_end.as_ref(),
            "No active streak"
        ),
        longest = thousands(s.longest_streak),
        longest_range = range(
            s.longest_streak_start.as_ref(),
            s.longest_streak_end.as_ref(),
            "N/A"
        ),
    ))
}

/// Background luminance under 0.5, read like PHP's `hexdec(substr(...))`.
fn is_dark(bg: &str) -> bool {
    let channel = |i: usize| {
        bg.get(i..(i + 2).min(bg.len()))
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .map_or(0.0, f64::from)
    };
    (0.299 * channel(0) + 0.587 * channel(2) + 0.114 * channel(4)) / 255.0 < 0.5
}

/// Trophy colors per level: background, border, text.
fn trophy_colors(level: &str, dark: bool) -> [&'static str; 3] {
    match (level, dark) {
        ("S", true) => ["ffd700", "ffc107", "ffd700"],
        ("A", true) => ["c0c0c0", "a0a0a0", "c0c0c0"],
        ("B", true) => ["cd7f32", "b87333", "cd7f32"],
        ("C", true) => ["e8e8e8", "cccccc", "b0b0b0"],
        ("D", true) => ["f0f0f0", "dddddd", "999999"],
        (_, true) => ["f5f5f5", "eeeeee", "777777"],
        ("S", false) => ["ffd700", "ffc107", "6d5300"],
        ("A", false) => ["c0c0c0", "a0a0a0", "404040"],
        ("B", false) => ["cd7f32", "b87333", "4a2f0e"],
        ("C", false) => ["e8e8e8", "cccccc", "555555"],
        ("D", false) => ["f0f0f0", "dddddd", "777777"],
        (_, false) => ["f5f5f5", "eeeeee", "aaaaaa"],
    }
}

async fn trophies(l: &mut Loader<'_>, v: &View) -> Result<String> {
    let trophies = l.trophies().await?;
    let t = &v.theme;
    let (no_frame, no_bg) = (v.flag("no_frame", false), v.flag("no_bg", false));
    let cols = v
        .get("column")
        .map_or(trophies.len().min(4), |c| {
            usize::try_from(leading_int(c).clamp(1, 10)).unwrap_or(1)
        })
        .max(1);
    let rows = trophies.len().div_ceil(cols);
    let (size, gap) = (120, 10);
    let width = cols * size + cols.saturating_sub(1) * gap + 20;
    let height = rows * size + rows.saturating_sub(1) * gap + 20;
    let dark = is_dark(&t.bg);
    let (fill, fill_opacity) = if no_bg {
        ("transparent".to_owned(), "0")
    } else {
        (format!("#{}", t.bg), "1")
    };
    let mut svg = format!(
        r##"{XML}<svg width="{width}" height="{height}" viewBox="0 0 {width} {height}" fill="none" xmlns="http://www.w3.org/2000/svg">
  <style>
    .trophy-title {{ font: 600 12px 'Segoe UI', Ubuntu, Sans-Serif; }}
    .trophy-level {{ font: 700 26px 'Segoe UI', Ubuntu, Sans-Serif; }}
    .trophy-value {{ font: 400 11px 'Segoe UI', Ubuntu, Sans-Serif; }}
    .trophy-icon {{ opacity: {icon_opacity}; }}
  </style>
"##,
        icon_opacity = if dark { "0.6" } else { "0.3" },
    );
    svg.push_str(&if v.hide_border {
        format!(
            "  <rect x=\"0\" y=\"0\" rx=\"4.5\" width=\"{width}\" height=\"{height}\" fill=\"{fill}\" fill-opacity=\"{fill_opacity}\" stroke=\"none\"/>\n"
        )
    } else {
        format!(
            "  <rect x=\"0.5\" y=\"0.5\" rx=\"4.5\" width=\"{}\" height=\"{}\" fill=\"{fill}\" fill-opacity=\"{fill_opacity}\" stroke=\"#{}\" stroke-opacity=\"1\"/>\n",
            width - 1,
            height - 1,
            t.border
        )
    });
    for (i, trophy) in trophies.iter().enumerate() {
        let [bg, border, text] = trophy_colors(&trophy.level, dark);
        let stroke = if no_frame {
            "none".to_owned()
        } else {
            format!("#{border}")
        };
        let (fill, fill_opacity) = if no_bg {
            ("transparent".to_owned(), "0")
        } else {
            (format!("#{bg}"), "0.15")
        };
        svg.push_str(&format!(
            r##"  <g transform="translate({x}, {y})">
    <rect x="0" y="0" rx="4" width="120" height="120" fill="{fill}" fill-opacity="{fill_opacity}" stroke="{stroke}" stroke-opacity="0.5"/>
    <g class="trophy-icon" transform="translate(45, 15)">
      <svg width="30" height="30" viewBox="0 0 16 16" fill="#{icon_color}">{icon}</svg>
    </g>
    <text class="trophy-level" text-anchor="middle" x="60" y="70" fill="#{text}">{level}</text>
    <text class="trophy-title" text-anchor="middle" x="60" y="90" fill="#{theme_text}">{name}</text>
    <text class="trophy-value" text-anchor="middle" x="60" y="108" fill="#{theme_text}" opacity="0.7">{value}</text>
  </g>
"##,
            x = 10 + i % cols * (size + gap),
            y = 10 + i / cols * (size + gap),
            icon_color = if dark { t.icon.as_str() } else { text },
            icon = icon(&trophy.icon),
            level = if trophy.level == "none" {
                "?"
            } else {
                &trophy.level
            },
            theme_text = t.text,
            name = esc(&trophy.name),
            value = thousands(trophy.value),
        ));
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

/// The line chart of a metrics block.
fn chart(t: &Theme, series: &[Point], w: f64, top: f64, step: usize, dots: bool) -> String {
    let (height, left) = (90.0, 44.0);
    let width = w - left - 24.0;
    let n = series.len();
    if n == 0 {
        return format!(
            "    <text class=\"muted\" x=\"{}\" y=\"{}\" text-anchor=\"middle\">No contributions yet</text>\n",
            num(w / 2.0),
            num(top + 50.0)
        );
    }
    let peak = series.iter().map(|p| p.count).max().unwrap_or(0).max(1);
    let mut path = Vec::new();
    let mut xs = Vec::new();
    let mut marks = String::new();
    for (i, p) in series.iter().enumerate() {
        let ratio = if n > 1 {
            i as f64 / (n - 1) as f64
        } else {
            0.5
        };
        let x = ((left + ratio * width) * 10.0).round() / 10.0;
        let y = ((height - p.count as f64 / peak as f64 * (height - 6.0)) * 10.0).round() / 10.0;
        xs.push(x);
        path.push(format!(
            "{} {} {}",
            if i == 0 { "M" } else { "L" },
            num(x),
            num(y)
        ));
        if (n - 1 - i).is_multiple_of(step) {
            if dots || n == 1 {
                marks.push_str(&format!(
                    "      <circle cx=\"{}\" cy=\"{}\" r=\"3.5\" fill=\"#{}\" stroke=\"#{}\" stroke-width=\"1.5\"/>\n",
                    num(x),
                    num(y),
                    t.icon,
                    t.bg
                ));
            }
            marks.push_str(&format!(
                "      <text class=\"muted\" x=\"{}\" y=\"106\" text-anchor=\"middle\">{}</text>\n",
                num(x),
                esc(&p.label)
            ));
        }
    }
    let line = path.join(" ");
    format!(
        r##"    <g transform="translate(0, {top})">
      <text class="muted" x="{axis}" y="4" text-anchor="end">{peak}</text>
      <text class="muted" x="{axis}" y="48" text-anchor="end">{mid}</text>
      <text class="muted" x="{axis}" y="90" text-anchor="end">0</text>
      <line x1="44" y1="90" x2="{axis_end}" y2="90" stroke="#{text}" stroke-opacity="0.2"/>
      <path d="{line} L {last} {h} L {first} {h} Z" fill="url(#metrics-area)"/>
      <path d="{line}" fill="none" stroke="#{icon}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
{marks}    </g>
"##,
        top = num(top),
        axis = num(left - 8.0),
        mid = (peak as f64 / 2.0).round(),
        axis_end = num(left + width),
        text = t.text,
        icon = t.icon,
        last = num(xs[n - 1]),
        first = num(xs[0]),
        h = num(height),
    )
}

struct Block {
    name: &'static str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

async fn metrics(
    l: &mut Loader<'_>,
    v: &View,
    width: f64,
    rows: Vec<(Vec<&'static str>, f64)>,
) -> Result<String> {
    let gap = 12.0;
    let mut blocks = Vec::new();
    let mut y = 0.0;
    for (names, height) in rows.into_iter().filter(|(names, _)| !names.is_empty()) {
        let count = names.len() as f64;
        let bw = (width - gap * (count - 1.0)) / count;
        for (i, name) in names.into_iter().enumerate() {
            blocks.push(Block {
                name,
                x: i as f64 * (bw + gap),
                y,
                w: bw,
                h: height,
            });
        }
        y += height + gap;
    }
    let needs = |names: &[&str]| blocks.iter().any(|b| names.contains(&b.name));

    // Only load what the blocks render: stats pays a query per year on a cold cache.
    let stats = if needs(&["profile", "dev-score", "general-stats"]) {
        Some(l.stats().await?)
    } else {
        None
    };
    let activity = if needs(&[
        "dev-score",
        "monthly-chart",
        "activity-graph",
        "general-stats",
    ]) {
        Some(l.activity().await?)
    } else {
        None
    };
    let langs: Vec<Language> = if needs(&["languages"]) {
        let hidden: HashSet<String> = v
            .get("hide_langs")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .collect();
        with_percentages(
            l.languages()
                .await?
                .into_iter()
                .filter(|lang| !hidden.contains(&lang.name.to_lowercase()))
                .collect(),
        )
    } else {
        Vec::new()
    };
    let (stats, activity) = (stats.unwrap_or_default(), activity.unwrap_or_default());

    let t = &v.theme;
    let total_height = num((y - gap).max(1.0));
    let width = num(width);
    let mut svg = format!(
        r##"{XML}<svg width="{width}" height="{total_height}" viewBox="0 0 {width} {total_height}" fill="none" xmlns="http://www.w3.org/2000/svg">
  <style>
    text {{ font-family: 'Segoe UI', Ubuntu, Sans-Serif; }}
    .profile {{ font-weight: 700; font-size: 28px; fill: #{title}; }}
    .title {{ font-weight: 600; font-size: 16px; fill: #{title}; }}
    .label {{ font-size: 12px; fill: #{text}; }}
    .value {{ font-weight: 600; font-size: 12px; fill: #{text}; }}
    .muted {{ font-size: 10px; fill: #{text}; opacity: 0.7; }}
    .grade {{ font-weight: 700; font-size: 22px; }}
    .icon {{ fill: #{icon}; }}
    @keyframes fadeIn {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
    .block {{ animation: fadeIn 0.4s ease forwards; opacity: 0; }}
  </style>
  <defs>
    <linearGradient id="metrics-area" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#{icon}" stop-opacity="0.4"/>
      <stop offset="100%" stop-color="#{icon}" stop-opacity="0.02"/>
    </linearGradient>
  </defs>
"##,
        title = t.title,
        text = t.text,
        icon = t.icon,
    );
    let stroke = if v.hide_border {
        "none".to_owned()
    } else {
        format!("#{}", t.border)
    };
    for (i, b) in blocks.iter().enumerate() {
        svg.push_str(&format!(
            "  <svg class=\"block\" style=\"animation-delay: {}ms\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">\n",
            i * 100,
            num(b.x),
            num(b.y),
            num(b.w),
            num(b.h)
        ));
        if b.name == "profile" {
            svg.push_str(&format!(
                "    <text class=\"profile\" x=\"{}\" y=\"32\" text-anchor=\"middle\">{}</text>\n",
                num(b.w / 2.0),
                esc(&stats.name)
            ));
        } else {
            svg.push_str(&format!(
                "    <rect x=\"0.5\" y=\"0.5\" rx=\"4.5\" width=\"{}\" height=\"{}\" fill=\"#{}\" stroke=\"{stroke}\"/>\n",
                num(b.w - 1.0),
                num(b.h - 1.0),
                t.bg
            ));
        }
        match b.name {
            "dev-score" => {
                let track = b.w - 40.0;
                svg.push_str(
                    "    <text class=\"title\" x=\"20\" y=\"30\">Developer Score</text>\n",
                );
                let metrics = [
                    (
                        "Contribution Days",
                        format!("{} days", activity.active_days),
                        "58a6ff",
                        activity.active_days as f64 / 365.0,
                    ),
                    (
                        "Community Reach",
                        format!("{} followers", thousands(stats.followers)),
                        "f0883e",
                        stats.followers as f64 / 1000.0,
                    ),
                    (
                        "Repositories",
                        format!("{} repos", thousands(stats.total_repos)),
                        "d29922",
                        stats.total_repos as f64 / 50.0,
                    ),
                    (
                        "Stars Earned",
                        format!("{} stars", thousands(stats.total_stars)),
                        "3fb950",
                        stats.total_stars as f64 / 1000.0,
                    ),
                ];
                for (j, (label, value, color, ratio)) in metrics.into_iter().enumerate() {
                    svg.push_str(&format!(
                        r##"    <g transform="translate(20, {y})">
      <text class="label" x="0" y="10">{label}</text>
      <text class="value" x="{track}" y="10" text-anchor="end">{value}</text>
      <rect x="0" y="16" width="{track}" height="4" rx="2" fill="#{text}" fill-opacity="0.15"/>
      <rect x="0" y="16" width="{fill}" height="4" rx="2" fill="#{color}"/>
    </g>
"##,
                        y = 50 + j * 30,
                        track = num(track),
                        text = t.text,
                        fill = num((track * ratio.min(1.0) * 10.0).round() / 10.0),
                    ));
                }
            }
            "general-stats" => {
                let grade = rank(&stats);
                let color = match grade {
                    "S" => "fbbf24",
                    g if g.starts_with('A') => "34d399",
                    g if g.starts_with('B') => "60a5fa",
                    _ => "9ca3af",
                };
                svg.push_str("    <text class=\"title\" x=\"20\" y=\"30\">GitHub Stats</text>\n");
                let rows = [
                    ("Total Stars", stats.total_stars, "star"),
                    ("Contributions (1y)", activity.total, "activity"),
                    ("Total Commits", stats.total_commits, "commit"),
                    ("Total PRs", stats.total_prs, "pr"),
                    ("Total Issues", stats.total_issues, "issue"),
                ];
                for (j, (label, value, name)) in rows.into_iter().enumerate() {
                    svg.push_str(&format!(
                        r##"    <g transform="translate(20, {y})">
      <svg class="icon" viewBox="0 0 16 16" width="14" height="14" x="0" y="-11">{icon}</svg>
      <text class="label" x="22" y="0">{label}</text>
      <text class="value" x="{x}" y="0" text-anchor="end">{value}</text>
    </g>
"##,
                        y = 64 + j * 27,
                        icon = icon(name),
                        x = num(b.w - 130.0),
                        value = thousands(value),
                    ));
                }
                svg.push_str(&format!(
                    r##"    <g transform="translate({x}, 100)">
      <circle r="34" fill="#{color}" fill-opacity="0.1" stroke="#{color}" stroke-width="2.5"/>
      <text class="grade" y="8" text-anchor="middle" fill="#{color}">{grade}</text>
      <text class="muted" y="56" text-anchor="middle">Rating</text>
    </g>
"##,
                    x = num(b.w - 62.0),
                ));
            }
            "languages" => {
                let bar = b.w - 40.0;
                let column = bar / 2.0;
                svg.push_str(&format!(
                    r##"    <text class="title" x="20" y="30">Most Used Languages</text>
    <defs>
      <clipPath id="metrics-lang-bar"><rect width="{bar}" height="10" rx="5"/></clipPath>
    </defs>
    <g transform="translate(20, 48)" clip-path="url(#metrics-lang-bar)">
      <rect width="{bar}" height="10" fill="#{text}" fill-opacity="0.15"/>
"##,
                    bar = num(bar),
                    text = t.text,
                ));
                let mut offset = 0.0;
                for lang in &langs {
                    let segment = (bar * lang.percentage).round() / 100.0;
                    svg.push_str(&format!(
                        "      <rect x=\"{}\" width=\"{}\" height=\"10\" fill=\"#{}\"/>\n",
                        num(offset),
                        num(segment),
                        esc(&lang.color)
                    ));
                    offset += segment;
                }
                svg.push_str("    </g>\n");
                for (j, lang) in langs.iter().enumerate() {
                    svg.push_str(&format!(
                        r##"    <g transform="translate({x}, {y})">
      <circle cx="5" cy="-4" r="5" fill="#{color}"/>
      <text class="label" x="16" y="0">{name}</text>
      <text class="muted" x="{pct_x}" y="0" text-anchor="end">{pct:.1}%</text>
    </g>
"##,
                        x = num(20.0 + (j % 2) as f64 * column),
                        y = 86 + j / 2 * 26,
                        color = esc(&lang.color),
                        name = esc(&lang.name),
                        pct_x = num(column - 16.0),
                        pct = lang.percentage,
                    ));
                }
            }
            "monthly-chart" => {
                svg.push_str(
                    "    <text class=\"title\" x=\"20\" y=\"30\">Monthly Contributions</text>\n",
                );
                svg.push_str(&chart(t, &activity.monthly, b.w, 52.0, 2, false));
            }
            "activity-graph" => {
                svg.push_str(
                    "    <text class=\"title\" x=\"20\" y=\"30\">Contribution Activity</text>\n",
                );
                if let (Some(first), Some(last)) = (activity.daily.first(), activity.daily.last()) {
                    let date = |p: &Point| p.date.clone().unwrap_or_default();
                    svg.push_str(&format!(
                        "    <text class=\"muted\" x=\"20\" y=\"48\">Daily contributions · {} – {}</text>\n",
                        esc(&format_date(&date(first), "%b %-d")),
                        esc(&format_date(&date(last), "%b %-d, %Y"))
                    ));
                }
                svg.push_str(&chart(t, &activity.daily, b.w, 62.0, 5, true));
            }
            _ => {}
        }
        svg.push_str("  </svg>\n");
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(num(12.0), "12");
        assert_eq!(num(12.345), "12.35");
        assert_eq!(leading_int(" 7abc"), 7);
        assert_eq!(leading_int("x"), 0);
        assert!(is_dark("1a1b27") && !is_dark("ffffff"));
        assert!(is_hex("fff") && !is_hex("ff;x") && !is_hex("123456789"));
        assert_eq!(esc("<a&'\">"), "&lt;a&amp;&#39;&quot;&gt;");
    }
}
