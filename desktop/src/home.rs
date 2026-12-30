//! Home: what needs you (approvals, replies you haven't read, open pull requests) over the
//! numbers the host counts from its log (`stats.get`, protocol 23): sessions, pull
//! requests, how long turns took and how long approvals waited. The sidebar's Home row
//! brings it back; it is also where the app starts.

use crate::bridge::Tag;
use crate::commands::{label as keys, run, Cmd};
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{App, Screen};
use crate::view::{now_ms, pr_color, unread_glyph, when_label};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::color::hex;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use std::time::{Duration, Instant};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How many days the sessions-per-day chart shows.
pub const CHART_DAYS: u32 = 14;
/// Sessions change in bursts; the numbers are asked for at most this often because of them.
const REFRESH_EVERY: Duration = Duration::from_secs(5);

/// The period the numbers cover.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Range {
    Today,
    Week,
    Month,
    All,
}

impl Range {
    pub fn heading(self) -> &'static str {
        match self {
            Range::Today => "Today",
            Range::Week => "Last 7 days",
            Range::Month => "Last 30 days",
            Range::All => "All time",
        }
    }
    /// Short comparison tag next to the section heading ("vs. prior 7d").
    fn vs_label(self) -> Option<&'static str> {
        match self {
            Range::Week => Some("vs. prior 7d"),
            Range::Month => Some("vs. prior 30d"),
            Range::Today | Range::All => None,
        }
    }
    /// What the period before is called, for hover tooltips. Today is still filling up,
    /// and everything has nothing before it.
    fn before(self) -> Option<&'static str> {
        match self {
            Range::Week => Some("the 7 days before"),
            Range::Month => Some("the 30 days before"),
            Range::Today | Range::All => None,
        }
    }
    /// Where the period starts (ms), given now and when today began.
    pub fn since(self, now: i64, day_start: i64) -> Option<i64> {
        match self {
            Range::Today => Some(day_start),
            Range::Week => Some(now - 7 * DAY_MS),
            Range::Month => Some(now - 30 * DAY_MS),
            Range::All => None,
        }
    }
}

/// How far local time is ahead of UTC at `at` (ms), in ms.
pub(crate) fn utc_offset_ms(at: i64) -> i64 {
    #[cfg(unix)]
    {
        let secs = (at / 1000) as libc::time_t;
        // SAFETY: `tm` is plain data that localtime_r fills in; both pointers are valid
        // for the call, and localtime_r (unlike localtime) keeps no shared state.
        let off = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&secs, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
        };
        off * 1000
    }
    #[cfg(not(unix))]
    {
        let _ = at;
        0
    }
}

/// When the day `now` falls in began, here (ms).
pub fn day_start(now: i64) -> i64 {
    day_start_at(now, utc_offset_ms(now))
}

fn day_start_at(now: i64, offset: i64) -> i64 {
    (now + offset).div_euclid(DAY_MS) * DAY_MS - offset
}

/// "21 Nov" for the local day that starts at `day_start` (ms).
pub(crate) fn day_label(day_start: i64, offset: i64) -> String {
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = (day_start + offset).div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = era;
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{d} {}", MONTHS[(month - 1) as usize])
}

/// "48.2M", "6.4M", "14.2K", "842".
pub fn compact_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 100_000 {
        format!("{}K", (n + 500) / 1_000)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// "42s", "3m 42s", "21h 40m".
pub fn span(ms: i64) -> String {
    let s = (ms.max(0) + 500) / 1000;
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Something on Home's "Needs you" list.
#[derive(Clone, Copy)]
pub enum Need<'a> {
    /// A request waiting for Approve or Deny.
    Approval(&'a PendingApproval),
    /// A structured multiple-choice question from an agent (`agenthost__ask_decision`).
    Decision(&'a AgentDecision),
    /// The agent finished a turn you haven't opened.
    Unread(&'a Session),
    /// A pull request the session opened is still open.
    OpenPr(&'a Session, &'a SessionPullRequest),
}

impl App {
    /// The host counts Home's numbers (protocol 23).
    pub fn host_has_stats(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 23)
    }

    /// The host computes the expanded Home stats: parallelism, autonomy, remote,
    /// off-hours, per-project breakdown and token usage (protocol 29).
    pub fn host_has_extended_stats(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 29)
    }

    /// Ask the host for Home's numbers, for the period chosen.
    pub fn refresh_stats(&mut self) {
        if !self.host_has_stats() {
            return;
        }
        let now = now_ms();
        let offset = utc_offset_ms(now);
        let day = day_start_at(now, offset);
        self.stats_gen += 1;
        self.stats_asked = Some(Instant::now());
        let p = StatsParams {
            since: self.stats_range.since(now, day),
            day_start: Some(day),
            days: CHART_DAYS,
            tz_offset_ms: Some(offset),
        };
        self.call(Tag::Stats(self.stats_gen), m::STATS_GET, serde_json::to_value(p).unwrap_or_default());
    }

    /// The same, unless they were asked for a moment ago.
    pub fn refresh_stats_soon(&mut self) {
        if self.stats_asked.is_none_or(|at| at.elapsed() >= REFRESH_EVERY) {
            self.refresh_stats();
        }
    }

    pub fn set_stats_range(&mut self, r: Range) {
        if r != self.stats_range {
            self.stats_range = r;
            // The old period's numbers under the new heading would mislead.
            self.stats = None;
            self.refresh_stats();
        }
    }

    /// Show Home.
    pub fn open_home(&mut self) {
        // What arrived in the session being left was on screen.
        self.mark_seen(false);
        if self.screen == Screen::Notes {
            self.save_note();
        }
        self.close_overlays();
        self.session_rename = None;
        self.screen = Screen::Home;
        self.refresh_stats();
    }

    /// What needs you, most pressing first: requests (longest waiting first), replies you
    /// haven't read (newest first), then open pull requests (newest first). A session has
    /// one row, for its most pressing reason: an open pull request does not list it again.
    pub fn needs(&self) -> Vec<Need<'_>> {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut approvals: Vec<&PendingApproval> = self.approvals.iter().collect();
        approvals.sort_by_key(|a| a.requested_at);
        let mut out: Vec<Need> = approvals.into_iter().filter(|a| seen.insert(a.session_id.as_str())).map(Need::Approval).collect();
        let mut decisions: Vec<&AgentDecision> = self.decisions.iter().collect();
        decisions.sort_by_key(|d| d.created_at);
        out.extend(decisions.into_iter().filter(|d| seen.insert(d.session_id.as_str())).map(Need::Decision));
        let mut unread: Vec<&Session> = self.sessions.iter().filter(|x| self.unread(x)).collect();
        unread.sort_by_key(|x| std::cmp::Reverse(x.updated_at));
        out.extend(unread.into_iter().filter(|x| seen.insert(x.session_id.as_str())).map(Need::Unread));
        let mut prs: Vec<(&Session, &SessionPullRequest)> = self.sessions.iter().filter_map(|x| open_pr(x).map(|p| (x, p))).collect();
        prs.sort_by_key(|(x, _)| std::cmp::Reverse(x.updated_at));
        out.extend(prs.into_iter().filter(|(x, _)| seen.insert(x.session_id.as_str())).map(|(x, p)| Need::OpenPr(x, p)));
        out
    }

    /// How many sessions wait for an answer or a look: the Home row's badge. Open pull
    /// requests are listed but not counted, or the badge would rarely go away.
    pub fn needs_count(&self) -> usize {
        self.needs().iter().filter(|n| !matches!(n, Need::OpenPr(..))).count()
    }

    /// Home's subtitle in the toolbar.
    pub fn home_summary(&self) -> String {
        let live = self.sessions.iter().filter(|x| !x.state.is_terminal()).count();
        let mut line = match live {
            0 => "No live sessions".to_string(),
            1 => "1 live session".to_string(),
            n => format!("{n} live sessions"),
        };
        match self.needs_count() {
            0 => {}
            1 => line.push_str(" · 1 needs you"),
            n => line.push_str(&format!(" · {n} need you")),
        }
        line
    }
}

// ---------------------------------------------------------------------------
// The screen
// ---------------------------------------------------------------------------

pub fn screen(s: &App, t: &Theme) -> El {
    let mut page = col().key("home-column").w_full().max_w(920.0).gap(22.0);
    let needs = s.needs();
    if !needs.is_empty() {
        page = page.child(needs_section(s, t, &needs));
    }
    page = if s.info.is_some() && !s.host_has_stats() {
        page.child(
            col()
                .key("home-old-host")
                .w_full()
                .gap(4.0)
                .child(heading(t, "Your numbers"))
                .child(t.small("This host does not count them yet. Update agenthostd to see sessions, pull requests and timings here.").wrap_anywhere()),
        )
    } else {
        let mut grid = col().w_full().gap(10.0).child(numbers(s, t));
        if s.host_has_extended_stats() {
            grid = grid.child(flow_strip(s, t));
        }
        grid = grid.child(lower(s, t));
        if s.host_has_extended_stats() {
            grid = grid.child(bottom_row(s, t));
        }
        page.child(grid)
    };
    col()
        .key("home")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().w_full().px(24.0).pt(22.0).pb(28.0).justify_center().child(page))
}

/// New Session, for the toolbar while Home shows.
pub fn toolbar_buttons(s: &App, t: &Theme) -> [El; 1] {
    [t.button_tx("New Session", Btn::Primary, Some(&keys(s.look, Cmd::NewSession)), |s, tx| run(s, Cmd::NewSession, tx)).key("home-new")]
}

/// The session's pull request, while it is open.
fn open_pr(x: &Session) -> Option<&SessionPullRequest> {
    x.pull_request.as_ref().filter(|p| p.state == Some(PullRequestState::Open))
}

/// Where a row's session lives, and its open pull request when the row is about something else.
fn place_and_pr(s: &App, x: &Session) -> String {
    match open_pr(x) {
        Some(p) => format!("{} · PR #{} open", place(s, x), p.number),
        None => place(s, x),
    }
}

fn heading(t: &Theme, title: &str) -> El {
    text(title.to_string()).font(TextStyle::new(if t.mac() { 15.0 } else { 16.0 }, 600.0)).color(t.text)
}

/// A card: the surface the tiles and the lists sit on.
fn card(t: &Theme) -> El {
    t.elevate(col().radius(t.card_radius).fill(t.card).border(1.0, t.card_border), 1)
}

// ---- Needs you ----------------------------------------------------------------------------

fn needs_section(s: &App, t: &Theme, needs: &[Need]) -> El {
    let now = now_ms();
    let mut list = card(t).key("home-needs").w_full().clip_rounded(t.card_radius).role("list");
    for (i, n) in needs.iter().enumerate() {
        if i > 0 {
            list = list.child(el().w_full().h(1.0).fill(Color::WHITE.alpha(0.06)));
        }
        list = list.child(need_row(s, t, *n, now));
    }
    let head = row().gap(8.0).center_y().child(heading(t, "Needs you")).child(t.small(needs.len().to_string()));
    col().w_full().gap(8.0).child(head).child(list)
}

fn place(s: &App, x: &Session) -> String {
    let ws = s.workspace(&x.workspace_id).map(|w| if w.kind == WorkspaceKind::Scratch { "Quick tasks".to_string() } else { w.name.clone() });
    match ws {
        Some(ws) => format!("{ws} · {}", x.agent.display_name()),
        None => x.agent.display_name().to_string(),
    }
}

fn need_row(s: &App, t: &Theme, n: Need, now: i64) -> El {
    let mac = t.mac();
    let (key, session_id, glyph, title, sub, when): (String, String, El, String, String, String) = match n {
        Need::Approval(a) => {
            let sess = s.session(&a.session_id);
            let what = a.summary.clone().unwrap_or_else(|| format!("Wants to use {} · {}", a.connector_name, a.tool));
            let sub = match sess {
                Some(x) => format!("{what} · {}", place_and_pr(s, x)),
                None => what,
            };
            let waited = when_label(a.requested_at, now, s.look);
            let when = if waited == "now" { "just asked".to_string() } else { format!("waiting {}", waited.trim_end_matches(" ago")) };
            (
                format!("need-approval-{}", a.approval_id),
                a.session_id.clone(),
                row().size(14.0, 14.0).center().child(t.dot(t.warn, if mac { 8.0 } else { 9.0 })),
                sess.map(|x| s.session_title(x)).unwrap_or_else(|| "A session".into()),
                sub,
                when,
            )
        }
        Need::Decision(d) => {
            let sess = s.session(&d.session_id);
            let sub = match sess {
                Some(x) => format!("{} · {}", d.title, place_and_pr(s, x)),
                None => d.title.clone(),
            };
            let waited = when_label(d.created_at, now, s.look);
            let when = if waited == "now" { "just asked".to_string() } else { format!("waiting {}", waited.trim_end_matches(" ago")) };
            (
                format!("need-decision-{}", d.decision_id),
                d.session_id.clone(),
                row().size(14.0, 14.0).center().child(t.dot(t.accent, if mac { 8.0 } else { 9.0 })),
                sess.map(|x| s.session_title(x)).unwrap_or_else(|| "A session".into()),
                sub,
                when,
            )
        }
        Need::Unread(x) => (
            format!("need-unread-{}", x.session_id),
            x.session_id.clone(),
            unread_glyph(t),
            s.session_title(x),
            format!("Your turn: the agent replied · {}", place_and_pr(s, x)),
            when_label(x.updated_at, now, s.look),
        ),
        Need::OpenPr(x, pr) => (
            format!("need-pr-{}", x.session_id),
            x.session_id.clone(),
            row().size(14.0, 14.0).center().child(icon(&ic::PULL_REQUEST, 13.0).color(pr_color(t, pr.state))),
            s.session_title(x),
            format!("Pull request #{} is open · {}", pr.number, place(s, x)),
            when_label(x.updated_at, now, s.look),
        ),
    };
    let label = format!("{title}: {sub}");
    let open = session_id.clone();
    let mut r = row()
        .key(key)
        .w_full()
        .min_h(if mac { 48.0 } else { 54.0 })
        .py(6.0)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .role("button")
        .label(label)
        .focusable(true)
        .hover(Color::WHITE.alpha(0.04))
        .on_press(move |s: &mut App| s.open_session(&open))
        .child(glyph)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(t.strong(title).truncate())
                .child(t.small(sub).truncate()),
        )
        .child(t.small(when));
    match n {
        Need::Approval(a) => {
            let (deny, approve) = (a.approval_id.clone(), a.approval_id.clone());
            r = r
                .child(t.small_button("Deny", move |s| s.respond(&deny, false)).key(format!("need-deny-{}", a.approval_id)))
                .child(t.button("Approve", Btn::Primary, None, move |s| s.respond(&approve, true)).key(format!("need-approve-{}", a.approval_id)));
        }
        Need::Decision(_) | Need::Unread(_) => r = r.child(icon(&ic::CHEVRON_R, 10.0).color(t.text3)),
        Need::OpenPr(x, pr) => {
            let url = pr.url.clone();
            r = r.child(
                t.icon_action(&ic::EXTERNAL, &format!("Open Pull Request #{} in the Browser", pr.number), move |s: &mut App, tx: &mut Tx| {
                    if tx.open_url(&url).is_err() {
                        s.error = Some("Could not open the pull request in a browser.".into());
                    }
                })
                .key(format!("need-pr-open-{}", x.session_id)),
            );
        }
    }
    r
}

// ---- The numbers --------------------------------------------------------------------------

fn numbers(s: &App, t: &Theme) -> El {
    let range = s.stats_range;
    let choices = [(Range::Today, "Today"), (Range::Week, "7 days"), (Range::Month, "30 days"), (Range::All, "All")];
    let mut picker = row().key("home-range").padding(2.0).gap(2.0).radius(7.0).fill(Color::WHITE.alpha(0.07)).role("radiogroup").focus_group();
    for (r, title) in choices {
        let on = r == range;
        let mut b = row()
            .key(format!("home-range-{}", title.to_lowercase().replace(' ', "-")))
            .h(if t.mac() { 22.0 } else { 26.0 })
            .px(10.0)
            .center()
            .radius(5.0)
            .role("radio")
            .label(r.heading().to_string())
            .checked(on)
            .focusable(true)
            .on_press(move |s: &mut App| s.set_stats_range(r))
            .child(text(title.to_string()).font(TextStyle::new(if t.mac() { 12.0 } else { 13.0 }, if on { MEDIUM } else { 400.0 })).color(if on { t.text } else { t.text2 }));
        b = if on { t.elevate(b.fill(Color::WHITE.alpha(0.16)), 1) } else { b.hover(Color::WHITE.alpha(0.06)) };
        picker = picker.child(b);
    }
    let mut title_group = row().grow(1.0).gap(10.0).center_y().child(heading(t, range.heading()));
    if let Some(vs) = range.vs_label() {
        title_group = title_group.child(t.faint(vs));
    }
    let head = row().w_full().gap(8.0).center_y().child(title_group).child(picker);

    let st = s.stats.as_ref();
    let now = st.map(|x| &x.now);
    let before = st.and_then(|x| x.before.as_ref()).filter(|_| range.before().is_some());
    let than = range.before().unwrap_or_default();

    let sessions = sessions_tile(t, st, now, before, than);
    let prs = prs_tile(t, st, now, before, than);
    let worked = agent_time_tile(t, now, before, than);
    let waited = waited_tile(t, now, before, than);

    let tiles = row().key("home-tiles").w_full().gap(10.0).flex_wrap().items_stretch().child(sessions).child(prs).child(worked).child(waited);
    col().key("home-numbers").w_full().gap(10.0).child(head).child(tiles)
}

/// Calmer emerald-teal green for the Home stat tiles (less neon than `t.ok`, which stays
/// crisp for small icons like the open-PR glyph in "Needs you").
fn stat_green(t: &Theme) -> Color {
    hex("#38a883").unwrap_or(t.ok)
}

/// Slightly lighter sage-emerald for pill and delta text on dark tile surfaces.
fn stat_green_text(t: &Theme) -> Color {
    hex("#63c2a2").unwrap_or(t.ok)
}

/// Base shell for a top KPI tile.
fn tile_card(t: &Theme, key: &str, a11y: String, tip: Option<String>) -> El {
    let mut c = card(t)
        .key(format!("home-tile-{key}"))
        .grow(1.0)
        .min_w(185.0)
        .w(185.0)
        .px(15.0)
        .py(13.0)
        .gap(11.0)
        .justify_between()
        .label(a11y);
    if let Some(h) = tip {
        c = c.help(h);
    }
    c
}

/// Hero number inside a KPI tile.
fn hero_value(t: &Theme, value: String) -> El {
    text(value).font(TextStyle::new(26.0, 600.0).lh(28.0)).color(t.text)
}

/// Compact rounded pill badge (e.g. "5 live", "76% merged", "100% ok").
fn badge_pill(label: String, fg: Color, bg: Color, dot: Option<Color>) -> El {
    let mut p = row().px(7.0).py(2.0).gap(5.0).center_y().radius(999.0).fill(bg);
    if let Some(c) = dot {
        p = p.child(el().size(6.0, 6.0).radius(3.0).fill(c));
    }
    p.child(text(label).font(TextStyle::new(11.0, MEDIUM).lh(14.0)).color(fg))
}

/// Compact directional delta chip ("↑ 1", "↑ 5h 37m", "↓ 13s").
fn delta_chip(label: String, fg: Color, bg: Color, tip: String) -> El {
    row()
        .px(6.0)
        .py(2.0)
        .center_y()
        .radius(5.0)
        .fill(bg)
        .help(tip)
        .child(text(label).font(TextStyle::new(11.0, MEDIUM).lh(14.0)).color(fg))
}

/// Thin proportional segmented bar (e.g. ended/live/failed or merged/open/closed).
fn segmented_bar(segments: &[(u32, Color)]) -> El {
    let total: u32 = segments.iter().map(|(n, _)| *n).sum();
    let mut bar = row().w_full().h(5.0).gap(2.0).radius(3.0).clip_rounded(3.0);
    if total == 0 {
        return bar.fill(Color::WHITE.alpha(0.08));
    }
    for (n, color) in segments {
        if *n > 0 {
            bar = bar.child(el().grow(*n as f32).min_w(3.0).h_full().fill(*color));
        }
    }
    bar
}

/// Small colored dot + label pair for compact legends.
fn dot_item(t: &Theme, color: Color, label: String, ink: Option<Color>) -> El {
    row()
        .gap(4.0)
        .center_y()
        .child(el().size(6.0, 6.0).radius(3.0).fill(color))
        .child(text(label).font(t.font_small()).color(ink.unwrap_or(t.text2)))
}

fn sessions_tile(t: &Theme, st: Option<&Stats>, now: Option<&StatsPeriod>, before: Option<&StatsPeriod>, than: &str) -> El {
    let val = now.map(|n| n.sessions.to_string()).unwrap_or_else(|| "–".into());
    let live = st.map(|x| x.sessions_live).unwrap_or(0);
    let ended = st.map(|x| x.sessions_ended).unwrap_or(0);
    let failed = st.map(|x| x.sessions_failed).unwrap_or(0);

    let green = stat_green(t);
    let green_text = stat_green_text(t);
    let mut head = row().w_full().gap(6.0).center_y().justify_between().child(t.small("Sessions"));
    if live > 0 {
        head = head.child(badge_pill(format!("{live} live"), green_text, green.alpha(0.14), Some(green)));
    }

    let mut hero = row().w_full().gap(8.0).center_y().child(hero_value(t, val.clone()));
    if let (Some(n), Some(b)) = (now, before) {
        let (chip, tip) = match n.sessions.cmp(&b.sessions) {
            std::cmp::Ordering::Greater => (format!("↑ {}", n.sessions - b.sessions), format!("Up {} from {than} ({})", n.sessions - b.sessions, b.sessions)),
            std::cmp::Ordering::Less => (format!("↓ {}", b.sessions - n.sessions), format!("Down {} from {than} ({})", b.sessions - n.sessions, b.sessions)),
            std::cmp::Ordering::Equal => ("=".into(), format!("Same as {than} ({})", b.sessions)),
        };
        hero = hero.child(delta_chip(chip, t.text2, Color::WHITE.alpha(0.07), tip));
    }

    let mut foot = col().w_full().gap(6.0).child(segmented_bar(&[(ended, t.accent), (live, green), (failed, t.danger)]));
    let sub = if st.is_none() {
        t.small("Counting…")
    } else if ended + live + failed == 0 {
        t.small("None started")
    } else if failed > 0 {
        row()
            .gap(6.0)
            .center_y()
            .child(t.small(format!("{ended} ended")))
            .child(t.faint("·"))
            .child(text(format!("{failed} failed")).font(t.font_small()).color(t.danger))
    } else {
        t.small(format!("{ended} ended · 0 failed"))
    };
    foot = foot.child(sub);

    let tip = st.map(|x| format!("{} sessions: {} ended, {} live, {} failed", x.now.sessions, x.sessions_ended, x.sessions_live, x.sessions_failed));
    tile_card(t, "sessions", format!("Sessions: {val}. {ended} ended, {live} live, {failed} failed"), tip).child(head).child(hero).child(foot)
}

/// Percentage `num / denom` (`0..=100`), never rounding `< 100%` up to `100`
/// or `> 0%` down to `0`.
fn honest_pct(num: u32, denom: u32) -> Option<u32> {
    if denom == 0 {
        return None;
    }
    if num >= denom {
        return Some(100);
    }
    if num == 0 {
        return Some(0);
    }
    let raw = (num as f64 * 100.0 / denom as f64).round() as u32;
    Some(raw.clamp(1, 99))
}

fn prs_tile(t: &Theme, st: Option<&Stats>, now: Option<&StatsPeriod>, before: Option<&StatsPeriod>, than: &str) -> El {
    let total = now.map(|n| n.pull_requests).unwrap_or(0);
    let val = now.map(|n| n.pull_requests.to_string()).unwrap_or_else(|| "–".into());
    let merged = st.map(|x| x.prs_merged).unwrap_or(0);
    let open = st.map(|x| x.prs_open).unwrap_or(0);
    let closed = st.map(|x| x.prs_closed).unwrap_or(0);
    let unknown = st.map(|x| x.prs_unknown).unwrap_or(0);
    let known = merged + open + closed;
    let pct = honest_pct(merged, known);

    let mut head = row().w_full().gap(6.0).center_y().justify_between().child(t.small("Pull requests"));
    if let Some(p) = pct {
        let pill_tip = if unknown > 0 {
            format!("{merged} of {known} checked pull {} merged ({unknown} unchecked)", plural(known, "request", "requests"))
        } else {
            format!("{merged} of {known} pull {} merged", plural(known, "request", "requests"))
        };
        head = head.child(badge_pill(format!("{p}% merged"), t.accent_text, t.accent.alpha(0.16), None).help(pill_tip));
    }

    let mut hero = row().w_full().gap(8.0).center_y().child(hero_value(t, val.clone()));
    if let (Some(n), Some(b)) = (now, before) {
        if n.pull_requests != b.pull_requests {
            let (chip, fg, bg, tip) = if n.pull_requests > b.pull_requests {
                let d = n.pull_requests - b.pull_requests;
                (format!("↑ {d}"), t.accent_text, t.accent.alpha(0.16), format!("Up {d} from {than} ({})", b.pull_requests))
            } else {
                let d = b.pull_requests - n.pull_requests;
                (format!("↓ {d}"), t.text2, Color::WHITE.alpha(0.07), format!("Down {d} from {than} ({})", b.pull_requests))
            };
            hero = hero.child(delta_chip(chip, fg, bg, tip));
        }
    }

    let green = stat_green(t);
    let closed_ink = Color::WHITE.alpha(0.32);
    let unknown_ink = Color::WHITE.alpha(0.18);
    let mut foot = col().w_full().gap(6.0).child(segmented_bar(&[(merged, t.accent), (open, green), (closed, closed_ink), (unknown, unknown_ink)]));
    let legend = if st.is_none() {
        t.small("Counting…")
    } else if total == 0 {
        t.small("None opened")
    } else {
        let mut r = row().w_full().gap(10.0).center_y().flex_wrap();
        if merged > 0 {
            r = r.child(dot_item(t, t.accent, merged.to_string(), None));
        }
        if open > 0 {
            r = r.child(dot_item(t, green, format!("{open} open"), None));
        }
        if closed > 0 {
            r = r.child(dot_item(t, closed_ink, closed.to_string(), None));
        }
        if unknown > 0 {
            r = r.child(dot_item(t, unknown_ink, format!("{unknown}?"), None));
        }
        r
    };
    foot = foot.child(legend);

    let tip = st.map(|_| {
        let mut parts = vec![format!("{merged} merged"), format!("{open} open"), format!("{closed} closed")];
        if unknown > 0 {
            parts.push(format!("{unknown} unchecked"));
        }
        format!("{total} pull requests: {}", parts.join(" · "))
    });
    tile_card(t, "prs", format!("Pull requests: {val}. {merged} merged, {open} open, {closed} closed"), tip).child(head).child(hero).child(foot)
}

fn agent_time_tile(t: &Theme, now: Option<&StatsPeriod>, before: Option<&StatsPeriod>, than: &str) -> El {
    let worked_ms = now.filter(|n| n.turns > 0).map(|n| n.turn_ms);
    let prev_worked_ms = before.filter(|b| b.turns > 0).map(|b| b.turn_ms);
    let val = worked_ms.map(span).unwrap_or_else(|| "–".into());
    let turns = now.map(|n| n.turns).unwrap_or(0);
    let avg = now.and_then(|n| n.avg_turn_ms());
    let prev_avg = before.and_then(|b| b.avg_turn_ms());

    let mut head = row().w_full().gap(6.0).center_y().justify_between().child(t.small("Agent time"));
    if let (Some(a), Some(b)) = (worked_ms, prev_worked_ms) {
        let (chip, fg, bg, tip) = if (a - b).abs() < 1000 {
            ("=".into(), t.text2, Color::WHITE.alpha(0.07), format!("Same as {than} ({})", span(b)))
        } else if a > b {
            (format!("↑ {}", span(a - b)), t.accent_text, t.accent.alpha(0.16), format!("Up {} from {than} ({})", span(a - b), span(b)))
        } else {
            (format!("↓ {}", span(b - a)), t.text2, Color::WHITE.alpha(0.07), format!("Down {} from {than} ({})", span(b - a), span(b)))
        };
        head = head.child(delta_chip(chip, fg, bg, tip));
    }

    let hero = row().w_full().center_y().child(hero_value(t, val.clone()));

    let mut foot = row().w_full().gap(6.0).pt(7.0).center_y().justify_between().border_sides([1.0, 0.0, 0.0, 0.0], Color::WHITE.alpha(0.07));
    if let (Some(avg_ms), true) = (avg, turns > 0) {
        let turn_word = if turns == 1 { "turn" } else { "turns" };
        let left = row()
            .gap(4.0)
            .center_y()
            .child(t.small(format!("{turns} {turn_word} ·")))
            .child(text(span(avg_ms)).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text));
        foot = foot.child(left);
        if let Some(prev) = prev_avg {
            if (avg_ms - prev).abs() >= 1000 {
                let (d, color, tip) = if avg_ms < prev {
                    (format!("↓ {}", span(prev - avg_ms)), stat_green_text(t), format!("Average turn {} faster than {than} ({})", span(prev - avg_ms), span(prev)))
                } else {
                    (format!("↑ {}", span(avg_ms - prev)), t.warn, format!("Average turn {} slower than {than} ({})", span(avg_ms - prev), span(prev)))
                };
                foot = foot.child(text(d).font(TextStyle::new(t.fs_small, MEDIUM)).color(color).help(tip));
            }
        }
    } else {
        foot = foot.child(t.small(if now.is_some() { "No turns finished" } else { "Counting…" }));
    }

    let tip = match avg {
        Some(a) => Some(format!("Total agent work across {turns} turns, excluding time waiting for approvals. Average turn: {}.", span(a))),
        None => Some("Total time agents spent working, excluding time waiting for approvals.".into()),
    };
    tile_card(t, "worked", format!("Agent time: {val}. {turns} turns"), tip).child(head).child(hero).child(foot)
}

fn waited_tile(t: &Theme, now: Option<&StatsPeriod>, before: Option<&StatsPeriod>, than: &str) -> El {
    let avg = now.and_then(|n| n.avg_wait_ms());
    let prev = before.and_then(|b| b.avg_wait_ms());
    let val = avg.map(span).unwrap_or_else(|| "–".into());
    let answered = now.map(|n| n.approvals_answered).unwrap_or(0);

    let mut head = row().w_full().gap(6.0).center_y().justify_between().child(t.small("Waited on you"));
    if answered > 0 {
        let word = if answered == 1 { "reply" } else { "replies" };
        head = head.child(t.faint(format!("{answered} {word}")));
    }

    let green = stat_green(t);
    let green_text = stat_green_text(t);
    let mut hero = row().w_full().gap(8.0).center_y().child(hero_value(t, val.clone()));
    if let (Some(a), Some(b)) = (avg, prev) {
        let (chip, fg, bg, tip) = if (a - b).abs() < 1000 {
            ("=".into(), t.text2, Color::WHITE.alpha(0.07), format!("Same as {than} ({})", span(b)))
        } else if a < b {
            (format!("↓ {}", span(b - a)), green_text, green.alpha(0.14), format!("{} faster than {than} ({})", span(b - a), span(b)))
        } else {
            (format!("↑ {}", span(a - b)), t.warn, t.warn.alpha(0.15), format!("{} slower than {than} ({})", span(a - b), span(b)))
        };
        hero = hero.child(delta_chip(chip, fg, bg, tip));
    }

    // 5-step response speed gauge: faster waits light fewer calm green bars, slower waits rise into amber.
    let (lit, gauge_color) = match avg {
        None => (0usize, green),
        Some(ms) if ms < 10_000 => (1, green),
        Some(ms) if ms < 30_000 => (2, green),
        Some(ms) if ms < 90_000 => (3, t.accent),
        Some(ms) if ms < 300_000 => (4, t.warn),
        Some(_) => (5, t.warn),
    };
    let mut gauge = row().w_full().h(5.0).gap(3.0);
    for i in 0..5 {
        gauge = gauge.child(el().grow(1.0).h_full().radius(3.0).fill(if i < lit { gauge_color } else { Color::WHITE.alpha(0.09) }));
    }
    let foot_label = if now.is_none() {
        "Counting…"
    } else if answered == 0 {
        "No approvals answered"
    } else {
        "Avg approval response"
    };
    let foot = col().w_full().gap(6.0).child(gauge).child(t.small(foot_label));

    let tip = Some(if answered == 0 {
        "Average time approvals waited for your answer.".into()
    } else {
        format!("Average wait for you to answer {answered} approval request{}.", if answered == 1 { "" } else { "s" })
    });
    tile_card(t, "waited", format!("Waited on you: {val}. {answered} replies"), tip).child(head).child(hero).child(foot)
}

// ---- Flow strip (Parallelism, Autonomy, Remote, Off-hours) --------------------------------

fn plural(n: u32, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

fn flow_cell(t: &Theme, key: &str, title: &str, value: String, value_color: Color, sub: String, tip: String, divider: bool) -> El {
    let mut cell = col()
        .key(format!("home-flow-{key}"))
        .grow(1.0)
        .min_w(185.0)
        .w(185.0)
        .px(16.0)
        .py(11.0)
        .gap(3.0)
        .label(format!("{title}: {value}. {sub}"))
        .help(tip)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .justify_between()
                .child(t.small(title))
                .child(text(value).font(TextStyle::new(15.0, 600.0).lh(18.0)).color(value_color)),
        )
        .child(t.small(sub).truncate());
    if divider {
        cell = cell.border_sides([0.0, 1.0, 0.0, 0.0], Color::WHITE.alpha(0.065));
    }
    cell
}

fn flow_strip(s: &App, t: &Theme) -> El {
    let st = s.stats.as_ref();
    let green_text = stat_green_text(t);

    // 1. Parallelism
    let (par_val, par_sub) = match st {
        None => ("–".into(), "Counting…".into()),
        Some(x) => match x.parallelism() {
            Some(ratio) => {
                let peak = x.peak_concurrent.max(1);
                let sub = if peak <= 1 {
                    format!("1 at a time · {} wall", span(x.wall_ms))
                } else {
                    format!("Up to {peak} at once · {} wall", span(x.wall_ms))
                };
                (format!("{ratio:.1}×"), sub)
            }
            None => ("–".into(), "No turns finished".into()),
        },
    };
    let par_tip = "How much agent work overlapped: total agent time divided by active wall-clock time.".to_string();

    // 2. Autonomy
    let (auto_val, auto_color, auto_sub) = match st {
        None => ("–".into(), t.text, "Counting…".into()),
        Some(x) => match x.autonomy_pct() {
            Some(pct) => {
                let color = if pct >= 85 { green_text } else { t.warn };
                let sub = if x.now.approvals_asked == 0 {
                    "No approvals needed".into()
                } else if let Some(tpa) = x.turns_per_approval() {
                    format!("{tpa:.1} turns per approval")
                } else {
                    format!("{} tool {}", x.tool_calls, plural(x.tool_calls, "call", "calls"))
                };
                (format!("{pct}%"), color, sub)
            }
            None => (
                "–".into(),
                t.text,
                if x.now.turns > 0 && x.now.approvals_asked == 0 {
                    "No approvals needed".into()
                } else if let Some(tpa) = x.turns_per_approval() {
                    format!("{tpa:.1} turns per approval")
                } else {
                    "No tool calls".into()
                },
            ),
        },
    };
    let auto_tip = "Share of tool calls that ran without asking for approval.".to_string();

    // 3. Remote
    let (remote_val, remote_sub) = match st {
        None => ("–".into(), "Counting…".into()),
        Some(x) => match x.remote_pct() {
            Some(pct) => {
                let ra = x.remote_approvals;
                let rp = x.remote_prompts;
                let sub = if ra + rp == 0 {
                    "All on this computer".into()
                } else {
                    format!("{ra} {} · {rp} {}", plural(ra, "approval", "approvals"), plural(rp, "prompt", "prompts"))
                };
                (format!("{pct}%"), sub)
            }
            None => ("–".into(), "No activity".into()),
        },
    };
    let remote_tip = "Share of your prompts and approval replies handled from paired remote devices.".to_string();

    // 4. Off-hours
    let (off_val, off_sub) = match st {
        None => ("–".into(), "Counting…".into()),
        Some(x) => match x.off_hours_pct() {
            Some(pct) => (span(x.off_hours_ms), format!("{pct}% of agent work")),
            None => ("–".into(), "No turns finished".into()),
        },
    };
    let off_tip = "Agent work outside weekday 9am–6pm local time (evenings, nights and weekends).".to_string();

    let radius = (t.card_radius - 1.0).max(6.0);
    row()
        .key("home-flow")
        .w_full()
        .radius(radius)
        .fill(Color::WHITE.alpha(0.028))
        .border(1.0, Color::WHITE.alpha(0.075))
        .clip_rounded(radius)
        .flex_wrap()
        .items_stretch()
        .child(flow_cell(t, "parallel", "Parallelism", par_val, t.text, par_sub, par_tip, true))
        .child(flow_cell(t, "autonomy", "Autonomy", auto_val, auto_color, auto_sub, auto_tip, true))
        .child(flow_cell(t, "remote", "Remote", remote_val, t.text, remote_sub, remote_tip, true))
        .child(flow_cell(t, "off-hours", "Off-hours", off_val, t.text, off_sub, off_tip, false))
}

// ---- Sessions per day, by agent, approvals ------------------------------------------------

fn lower(s: &App, t: &Theme) -> El {
    row().key("home-lower").w_full().gap(10.0).flex_wrap().items_stretch().child(chart(s, t)).child(by_agent(s, t)).child(approvals(s, t))
}

fn card_head(t: &Theme, title: &str, note: String) -> El {
    row().w_full().gap(8.0).center_y().child(t.strong(title).grow(1.0)).child(t.small(note))
}

fn chart(s: &App, t: &Theme) -> El {
    const PLOT_H: f32 = 96.0;
    let range = s.stats_range;
    let split_week = range == Range::Week;
    let head = if split_week {
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(t.strong("Sessions per day").grow(1.0))
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(row().gap(4.0).center_y().child(el().size(7.0, 7.0).radius(2.0).fill(t.accent.alpha(0.32))).child(t.faint("Prior 7d")))
                    .child(row().gap(4.0).center_y().child(el().size(7.0, 7.0).radius(2.0).fill(t.accent)).child(t.small("Last 7d"))),
            )
    } else {
        card_head(t, "Sessions per day", format!("last {CHART_DAYS} days"))
    };
    let c = card(t).key("home-chart").grow(1.45).min_w(300.0).w(300.0).padding(15.0).gap(10.0).child(head);
    let Some(st) = s.stats.as_ref().filter(|x| !x.daily.is_empty()) else {
        return c.child(col().w_full().h(PLOT_H + 30.0).center().child(t.small(if s.stats.is_some() { "No days to show" } else { "Counting…" })));
    };
    let max = st.daily.iter().copied().max().unwrap_or(0);
    let n = st.daily.len();
    let now = now_ms();
    let offset = utc_offset_ms(now);
    let today = day_start(now);
    let split_at = if split_week && n >= 14 { n - 7 } else if range == Range::Today { n - 1 } else { 0 };
    // Label the overall peak, the active-week peak (if different), and today.
    let tallest = st.daily.iter().position(|v| *v == max && max > 0);
    let active_tallest = if split_week && split_at > 0 {
        let active_max = st.daily[split_at..].iter().copied().max().unwrap_or(0);
        (active_max > 0).then(|| st.daily[split_at..].iter().position(|v| *v == active_max).map(|idx| split_at + idx)).flatten()
    } else {
        None
    };

    let mut plot = row().key("home-bars").w_full().h(PLOT_H + 18.0).gap(if n > 20 { 2.0 } else { 6.0 }).items_end().border_sides([0.0, 0.0, 1.0, 0.0], Color::WHITE.alpha(0.12));
    if max > 0 {
        let avg = st.daily.iter().map(|&v| v as f32).sum::<f32>() / n as f32;
        if avg > 0.0 {
            let avg_y = (avg / max as f32 * PLOT_H).clamp(4.0, PLOT_H - 12.0);
            plot = plot.child(
                col()
                    .pin(Some(0.0), None, Some(0.0), Some(avg_y))
                    .items_end()
                    .gap(2.0)
                    .child(text(format!("avg {avg:.1}")).font(TextStyle::new(10.0, 400.0).lh(12.0)).color(t.text3))
                    .child(el().w_full().h(1.0).fill(Color::WHITE.alpha(0.14))),
            );
        }
    }
    for (i, v) in st.daily.iter().copied().enumerate() {
        let day = today - (n - 1 - i) as i64 * DAY_MS;
        let is_today = i + 1 == n;
        let in_window = i >= split_at;
        let date = if is_today { "Today".to_string() } else { day_label(day, offset) };
        let bar_h = if v == 0 { 2.0 } else { (v as f32 / max as f32 * PLOT_H).max(4.0) };
        let mut bar = el().w_full().h(bar_h);
        bar = if v == 0 {
            bar.fill(Color::WHITE.alpha(if in_window { 0.18 } else { 0.09 }))
        } else if is_today {
            bar.corners([4.0, 4.0, 0.0, 0.0]).fill(t.accent.alpha(0.68)).border_sides([1.0, 1.0, 0.0, 1.0], t.accent_text)
        } else if !in_window {
            bar.corners([4.0, 4.0, 0.0, 0.0]).fill(t.accent.alpha(if Some(i) == tallest { 0.36 } else { 0.28 }))
        } else if Some(i) == active_tallest {
            bar.corners([4.0, 4.0, 0.0, 0.0]).fill(t.accent_text)
        } else {
            bar.corners([4.0, 4.0, 0.0, 0.0]).fill(t.accent)
        };
        let mut one = col()
            .key(format!("home-bar-{i}"))
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .justify_end()
            .items_center()
            .gap(2.0)
            .label(format!("{date}: {v} session{}", if v == 1 { "" } else { "s" }))
            .help(format!("{date}: {v} session{}", if v == 1 { "" } else { "s" }));
        if v > 0 && (Some(i) == tallest || Some(i) == active_tallest || is_today) {
            let ink = if is_today || in_window { t.text } else { t.text2 };
            one = one.child(text(v.to_string()).font(TextStyle::new(10.0, if is_today { 600.0 } else { 400.0 }).lh(12.0)).color(ink));
        }
        plot = plot.child(one.child(bar));
    }
    let first = today - (n as i64 - 1) * DAY_MS;
    let mut axis = row().w_full().justify_between().child(t.faint(day_label(first, offset)));
    if n >= 7 {
        axis = axis.child(t.faint(day_label(today - (n as i64 / 2) * DAY_MS, offset)));
    }
    c.child(plot).child(axis.child(t.small("Today")))
}

fn by_agent(s: &App, t: &Theme) -> El {
    let mut c = card(t).key("home-agents").grow(1.0).min_w(220.0).w(220.0).padding(15.0).gap(12.0).child(card_head(t, "By agent", "sessions · avg turn".into()));
    let agents = s.stats.as_ref().map(|x| x.agents.as_slice()).unwrap_or_default();
    if agents.is_empty() {
        return c.child(t.small(if s.stats.is_some() { "No sessions in this period" } else { "Counting…" }));
    }
    let most = agents.iter().map(|a| a.sessions).max().unwrap_or(1).max(1);
    let soft_blue = if t.mac() { t.accent.alpha(0.58) } else { t.accent_text };
    let green = stat_green(t);
    let palette = [t.accent, green, soft_blue, green.alpha(0.55)];
    for (idx, a) in agents.iter().enumerate() {
        let color = palette[idx % palette.len()];
        let avg = if a.turns > 0 { span(a.turn_ms / a.turns as i64) } else { "–".into() };
        let frac = (a.sessions as f32 / most as f32).clamp(0.0, 1.0);
        let mut track = row().w_full().h(6.0).radius(3.0).fill(Color::WHITE.alpha(0.07));
        if a.sessions > 0 {
            track = track.child(el().w_frac(frac).min_w(6.0).h(6.0).radius(3.0).fill(color));
        }
        let name = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(7.0)
            .center_y()
            .child(el().size(7.0, 7.0).radius(3.5).fill(color))
            .child(t.label(a.agent.display_name()).grow(1.0).min_w(0.0).truncate());
        let stats = row()
            .gap(4.0)
            .center_y()
            .child(text(a.sessions.to_string()).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text))
            .child(t.small(format!("· {avg}")));
        c = c.child(
            col()
                .key(format!("home-agent-{}", a.agent.as_str()))
                .w_full()
                .gap(6.0)
                .child(row().w_full().gap(8.0).center_y().child(name).child(stats))
                .child(track),
        );
    }
    c
}

/// Shorten noisy connector prefixes ("Supabase-Supermeme" -> "Supabase") while keeping the
/// tool name intact; the full label stays on the row's hover tooltip.
fn split_asked_label(label: &str) -> (Option<&str>, &str) {
    match label.split_once(" · ") {
        Some((prefix, tool)) => (Some(prefix.split('-').next().unwrap_or(prefix)), tool),
        None => (None, label),
    }
}

fn approvals(s: &App, t: &Theme) -> El {
    let now = s.stats.as_ref().map(|x| &x.now);
    let mut head = row().w_full().gap(6.0).center_y().child(t.strong("Approvals").grow(1.0));
    if let Some(n) = now {
        head = head.child(t.small(n.approvals_asked.to_string()));
        let denom = n.approvals_asked.max(n.approvals_answered);
        if let Some(pct) = honest_pct(n.approvals_approved, denom) {
            let denied = n.approvals_answered.saturating_sub(n.approvals_approved);
            let unanswered = n.approvals_asked.saturating_sub(n.approvals_answered);
            let mut parts = if n.approvals_asked >= n.approvals_answered {
                vec![format!("{} of {} approved", n.approvals_approved, n.approvals_asked)]
            } else {
                vec![format!("{} of {} answered approved ({} asked)", n.approvals_approved, n.approvals_answered, n.approvals_asked)]
            };
            if denied > 0 {
                parts.push(format!("{denied} denied"));
            }
            if unanswered > 0 {
                parts.push(format!("{unanswered} unanswered"));
            }
            let green = stat_green(t);
            let (fg, bg) = if pct >= 85 { (stat_green_text(t), green.alpha(0.14)) } else { (t.warn, t.warn.alpha(0.15)) };
            head = head.child(badge_pill(format!("{pct}% ok"), fg, bg, None).help(parts.join(" · ")));
        }
    }
    let c = card(t).key("home-approvals").grow(1.15).min_w(220.0).w(220.0).padding(15.0).gap(10.0).child(head);
    let asked = s.stats.as_ref().map(|x| x.asked_most.as_slice()).unwrap_or_default();
    if asked.is_empty() {
        return c.child(t.small(if s.stats.is_some() { "Nothing asked in this period" } else { "Counting…" }));
    }
    let max = asked.iter().map(|a| a.count).max().unwrap_or(1).max(1);
    let mut list = col().w_full().gap(5.0);
    for (i, a) in asked.iter().enumerate() {
        let frac = (a.count as f32 / max as f32).clamp(0.08, 1.0);
        let (prefix, main) = split_asked_label(&a.label);
        let main_el = if a.code || prefix.is_some() {
            text(main.to_string()).font(TextStyle::new(t.fs_mono_small, 400.0).mono()).color(t.text)
        } else {
            t.label(main.to_string())
        };
        let mut label_row = row().grow(1.0).min_w(0.0).gap(6.0).center_y();
        if let Some(p) = prefix {
            label_row = label_row.child(text(p.to_string()).font(TextStyle::new(t.fs_small - 0.5, 400.0)).color(t.text2));
        }
        label_row = label_row.child(main_el.grow(1.0).min_w(0.0).truncate());
        let bar_row = row()
            .key(format!("home-asked-{i}"))
            .w_full()
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .clip_rounded(6.0)
            .help(format!("{}: {} request{}", a.label, a.count, if a.count == 1 { "" } else { "s" }))
            .child(el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w_frac(frac).radius(6.0).fill(t.accent.alpha(0.14)))
            .child(label_row)
            .child(text(a.count.to_string()).font(TextStyle::new(t.fs_small, 600.0)).color(t.text));
        list = list.child(bar_row);
    }
    c.child(list)
}

// ---- Bottom 50 / 50 row: By project & Tokens ----------------------------------------------

fn bottom_row(s: &App, t: &Theme) -> El {
    row()
        .key("home-bottom")
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .items_stretch()
        .child(by_project(s, t))
        .child(tokens_card(s, t))
}

fn by_project(s: &App, t: &Theme) -> El {
    let mut c = card(t)
        .key("home-projects")
        .grow(1.0)
        .min_w(300.0)
        .w(300.0)
        .padding(15.0)
        .gap(12.0)
        .child(card_head(t, "By project", "sessions · PRs · agent time".into()));
    let projects = s.stats.as_ref().map(|x| x.projects.as_slice()).unwrap_or_default();
    if projects.is_empty() {
        return c.child(t.small(if s.stats.is_some() { "No projects in this period" } else { "Counting…" }));
    }
    let most = projects.iter().map(|p| p.sessions).max().unwrap_or(1).max(1);
    let soft_blue = if t.mac() { t.accent.alpha(0.58) } else { t.accent_text };
    let green = stat_green(t);
    let palette = [t.accent, green, soft_blue, green.alpha(0.55)];
    let mut rows = col().w_full().gap(10.0);
    for (idx, p) in projects.iter().take(5).enumerate() {
        let color = if p.scratch { Color::WHITE.alpha(0.34) } else { palette[idx % palette.len()] };
        let frac = (p.sessions as f32 / most as f32).clamp(0.0, 1.0);
        let mut track = row().grow(1.0).min_w(48.0).h(6.0).radius(3.0).fill(Color::WHITE.alpha(0.07));
        if p.sessions > 0 {
            track = track.child(el().w_frac(frac).min_w(6.0).h(6.0).radius(3.0).fill(color));
        }
        let name_el = if p.scratch {
            text(p.name.clone()).font(TextStyle::new(t.fs_small + 0.5, MEDIUM)).color(t.text2)
        } else {
            text(p.name.clone()).font(TextStyle::new(t.fs_small + 0.5, MEDIUM)).color(t.text)
        };
        let mut tail = String::new();
        if p.pull_requests > 0 {
            tail.push_str(&format!(" · {} {}", p.pull_requests, plural(p.pull_requests, "PR", "PRs")));
        }
        if p.turn_ms > 0 {
            tail.push_str(&format!(" · {}", span(p.turn_ms)));
        }
        let stats = row()
            .gap(0.0)
            .center_y()
            .child(text(p.sessions.to_string()).font(TextStyle::new(t.fs_small, MEDIUM)).color(if p.scratch { t.text2 } else { t.text }))
            .child(t.small(tail));
        let tip = format!(
            "{}: {} {}, {} {}, {} agent time",
            p.name,
            p.sessions,
            plural(p.sessions, "session", "sessions"),
            p.pull_requests,
            plural(p.pull_requests, "PR", "PRs"),
            span(p.turn_ms)
        );
        rows = rows.child(
            row()
                .key(format!("home-project-{}", p.workspace_id))
                .w_full()
                .gap(10.0)
                .center_y()
                .help(tip)
                .child(name_el.w(96.0).truncate())
                .child(track)
                .child(stats),
        );
    }
    c = c.child(rows);
    c
}

/// Scale `u64` token buckets into `u32` weights for `segmented_bar` without overflow.
fn token_bar_weights(cached: u64, input: u64, output: u64) -> (u32, u32, u32) {
    let total = cached.saturating_add(input).saturating_add(output);
    if total == 0 {
        return (0, 0, 0);
    }
    let scale = |n: u64| -> u32 {
        if n == 0 {
            0
        } else {
            ((n as f64 / total as f64) * 10_000.0).round().max(1.0) as u32
        }
    };
    (scale(cached), scale(input), scale(output))
}

fn tokens_card(s: &App, t: &Theme) -> El {
    let st = s.stats.as_ref();
    let tok = st.map(|x| &x.tokens);
    let total = tok.map(TokenStats::total).unwrap_or(0);
    let green = stat_green(t);
    let green_text = stat_green_text(t);
    let soft_blue = if t.mac() { t.accent.alpha(0.58) } else { t.accent_text };

    let mut left_head = row().gap(8.0).center_y().child(t.strong("Tokens"));
    if total > 0 {
        left_head = left_head.child(text(compact_tokens(total)).font(TextStyle::new(t.fs_small + 0.5, 600.0)).color(t.text2));
    }
    let mut head = row().w_full().gap(8.0).center_y().justify_between().child(left_head);
    let mut right_head = row().gap(6.0).center_y();
    if let Some(pct) = tok.and_then(TokenStats::cache_hit_pct) {
        right_head = right_head.child(
            badge_pill(format!("{pct}% cached"), green_text, green.alpha(0.14), None)
                .help(format!("{} of {} input tokens served from prompt cache", compact_tokens(tok.map_or(0, |x| x.cached)), compact_tokens(tok.map_or(0, |x| x.cached + x.input)))),
        );
    }
    if s.host_has_usage() {
        right_head = right_head.child(
            text("Details →")
                .font(TextStyle::new(11.0, MEDIUM))
                .color(t.accent_text),
        );
    }
    head = head.child(right_head);

    let mut c = card(t)
        .key("home-tokens")
        .grow(1.0)
        .min_w(300.0)
        .w(300.0)
        .padding(15.0)
        .gap(12.0)
        .justify_between()
        .child(head);
    if s.host_has_usage() {
        c = c
            .role("button")
            .label("Open Usage details")
            .help("Inspect token breakdown, MCP schemas & session forensics in Settings → Usage")
            .focusable(true)
            .hover(Color::WHITE.alpha(0.045))
            .on_press(|s: &mut App| s.open_usage(crate::model::UsageSubTab::Overview));
    }

    let Some(st) = st else {
        return c.child(t.small("Counting…"));
    };
    if st.tokens.is_empty() {
        return c.child(t.small("No token usage reported by agents in this period"));
    }

    let (w_cached, w_in, w_out) = token_bar_weights(st.tokens.cached, st.tokens.input, st.tokens.output);
    let mut legend = row().w_full().gap(14.0).center_y().flex_wrap();
    if st.tokens.cached > 0 {
        legend = legend.child(dot_item(t, green, format!("{} cached", compact_tokens(st.tokens.cached)), None));
    }
    if st.tokens.input > 0 {
        legend = legend.child(dot_item(t, t.accent, format!("{} in", compact_tokens(st.tokens.input)), None));
    }
    if st.tokens.output > 0 {
        legend = legend.child(dot_item(t, soft_blue, format!("{} out", compact_tokens(st.tokens.output)), None));
    }
    let bar_block = col()
        .w_full()
        .gap(6.0)
        .child(segmented_bar(&[(w_cached, green), (w_in, t.accent), (w_out, soft_blue)]))
        .child(legend);

    let palette = [t.accent, green, soft_blue, green.alpha(0.55)];
    let mut per_agent = col().w_full().gap(6.0).pt(8.0).border_sides([1.0, 0.0, 0.0, 0.0], Color::WHITE.alpha(0.065));
    let mut any_agent = false;
    for (idx, a) in st.agents.iter().enumerate() {
        if a.tokens.is_empty() {
            continue;
        }
        any_agent = true;
        let color = palette[idx % palette.len()];
        let name = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(7.0)
            .center_y()
            .child(el().size(6.0, 6.0).radius(3.0).fill(color))
            .child(t.small(a.agent.display_name()).color(t.text).grow(1.0).min_w(0.0).truncate());
        let mut right = row()
            .gap(0.0)
            .center_y()
            .child(text(compact_tokens(a.tokens.total())).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text));
        if let Some(pct) = a.tokens.cache_hit_pct() {
            right = right.child(t.small(format!(" · {pct}% cached")));
        }
        per_agent = per_agent.child(
            row()
                .key(format!("home-tokens-agent-{}", a.agent.as_str()))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(name)
                .child(right),
        );
    }

    let c = c.child(bar_block);
    if any_agent { c.child(per_agent) } else { c }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_as_times() {
        assert_eq!(span(0), "0s");
        assert_eq!(span(42_400), "42s");
        assert_eq!(span(222_000), "3m 42s");
        assert_eq!(span(185_000), "3m 05s");
        assert_eq!(span(78_000_000), "21h 40m");
    }

    #[test]
    fn days_start_at_local_midnight() {
        let hour = 3_600_000;
        // 2026-12-04 00:00 UTC is day 20_791 since 1970.
        let midnight = 20_791 * DAY_MS;
        assert_eq!(day_start_at(midnight + 5 * hour, 0), midnight);
        // Two hours east of UTC the day began two hours earlier, and 23:00 UTC is tomorrow.
        assert_eq!(day_start_at(midnight + 5 * hour, 2 * hour), midnight - 2 * hour);
        assert_eq!(day_start_at(midnight + 23 * hour, 2 * hour), midnight + 22 * hour);
        // West of UTC, 01:00 UTC is still yesterday.
        assert_eq!(day_start_at(midnight + hour, -8 * hour), midnight - 16 * hour);
        assert_eq!(day_label(midnight, 0), "4 Dec");
        assert_eq!(day_label(midnight - 13 * DAY_MS, 0), "21 Nov");
        assert_eq!(day_label(midnight - 2 * hour, 2 * hour), "4 Dec");
        assert_eq!(day_label(0, 0), "1 Jan");
        assert_eq!(day_label(59 * DAY_MS, 0), "1 Mar");
    }

    #[test]
    fn ranges_start_where_they_say() {
        let now = 100 * DAY_MS + 5;
        assert_eq!(Range::Today.since(now, 100 * DAY_MS), Some(100 * DAY_MS));
        assert_eq!(Range::Week.since(now, 100 * DAY_MS), Some(93 * DAY_MS + 5));
        assert_eq!(Range::Month.since(now, 100 * DAY_MS), Some(70 * DAY_MS + 5));
        assert_eq!(Range::All.since(now, 100 * DAY_MS), None);
    }

    #[test]
    fn splits_connector_prefix_from_tool_name() {
        assert_eq!(split_asked_label("Supabase-Supermeme · execute_sql"), (Some("Supabase"), "execute_sql"));
        assert_eq!(split_asked_label("nano · write_html"), (Some("nano"), "write_html"));
        assert_eq!(split_asked_label("git_fetch"), (None, "git_fetch"));
    }

    #[test]
    fn compacts_token_counts() {
        assert_eq!(compact_tokens(0), "0");
        assert_eq!(compact_tokens(842), "842");
        assert_eq!(compact_tokens(14_200), "14.2K");
        assert_eq!(compact_tokens(420_000), "420K");
        assert_eq!(compact_tokens(48_200_000), "48.2M");
        assert_eq!(compact_tokens(1_250_000_000), "1.2B");
    }

    #[test]
    fn honest_pct_never_rounds_partial_to_extremes() {
        assert_eq!(honest_pct(0, 0), None);
        assert_eq!(honest_pct(0, 3), Some(0));
        assert_eq!(honest_pct(1, 300), Some(1));
        assert_eq!(honest_pct(211, 212), Some(99));
        assert_eq!(honest_pct(212, 266), Some(80));
        assert_eq!(honest_pct(266, 266), Some(100));
        assert_eq!(honest_pct(35, 46), Some(76));
    }
}
