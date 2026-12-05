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
    /// What the period before is called, where comparing with it means something. Today
    /// is still filling up, and everything has nothing before it.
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
fn utc_offset_ms(at: i64) -> i64 {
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
fn day_label(day_start: i64, offset: i64) -> String {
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

    /// Ask the host for Home's numbers, for the period chosen.
    pub fn refresh_stats(&mut self) {
        if !self.host_has_stats() {
            return;
        }
        let now = now_ms();
        let day = day_start(now);
        self.stats_gen += 1;
        self.stats_asked = Some(Instant::now());
        let p = StatsParams { since: self.stats_range.since(now, day), day_start: Some(day), days: CHART_DAYS };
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
        page.child(numbers(s, t)).child(lower(s, t))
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
        Need::Unread(_) => r = r.child(icon(&ic::CHEVRON_R, 10.0).color(t.text3)),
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
    let head = row().w_full().gap(8.0).center_y().child(heading(t, range.heading()).grow(1.0)).child(picker);

    let st = s.stats.as_ref();
    let now = st.map(|x| &x.now);
    let before = st.and_then(|x| x.before.as_ref()).filter(|_| range.before().is_some());
    let than = range.before().unwrap_or_default();
    let count = |v: Option<u32>| v.map(|n| n.to_string()).unwrap_or_else(|| "–".into());
    // "↑ 5 on the 7 days before", for a count.
    let more = |a: u32, b: u32| -> String {
        match a.cmp(&b) {
            std::cmp::Ordering::Greater => format!("↑ {} on {than}", a - b),
            std::cmp::Ordering::Less => format!("↓ {} on {than}", b - a),
            std::cmp::Ordering::Equal => format!("Same as {than}"),
        }
    };
    // The same for a time; nothing when either period has none to compare.
    let longer = |a: Option<i64>, b: Option<i64>| -> Option<String> {
        let (a, b) = (a?, b?);
        Some(if (a - b).abs() < 1000 { format!("Same as {than}") } else if a > b { format!("↑ {} on {than}", span(a - b)) } else { format!("↓ {} on {than}", span(b - a)) })
    };
    let parts = |v: &[(u32, &str)]| -> String { v.iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{n} {w}")).collect::<Vec<_>>().join(" · ") };

    let sessions = tile(
        t,
        "sessions",
        "Sessions",
        count(now.map(|n| n.sessions)),
        st.map(|x| parts(&[(x.sessions_ended, "ended"), (x.sessions_failed, "failed"), (x.sessions_live, "live")])).filter(|l| !l.is_empty()).unwrap_or_else(|| "None started".into()),
        now.zip(before).map(|(n, b)| more(n.sessions, b.sessions)),
    );
    let prs = tile(
        t,
        "prs",
        "Pull requests",
        count(now.map(|n| n.pull_requests)),
        st.map(|x| parts(&[(x.prs_merged, "merged"), (x.prs_open, "open"), (x.prs_closed, "closed"), (x.prs_unknown, "unchecked")])).filter(|l| !l.is_empty()).unwrap_or_else(|| "None opened".into()),
        st.filter(|x| x.now.pull_requests > 0).map(|x| format!("{}% merged", (x.prs_merged as f32 * 100.0 / x.now.pull_requests as f32).round() as u32)),
    );
    let turn = tile(
        t,
        "turn",
        "Average turn",
        now.and_then(|n| n.avg_turn_ms()).map(span).unwrap_or_else(|| "–".into()),
        "From the agent starting on a message to its reply".into(),
        longer(now.and_then(|n| n.avg_turn_ms()), before.and_then(|b| b.avg_turn_ms())),
    );
    let waited = tile(
        t,
        "waited",
        "Waited on you",
        now.and_then(|n| n.avg_wait_ms()).map(span).unwrap_or_else(|| "–".into()),
        match now.map(|n| n.approvals_answered) {
            Some(0) | None => "No approvals answered".into(),
            Some(1) => "For the 1 approval you answered".into(),
            Some(n) => format!("On average, for {n} approvals"),
        },
        longer(now.and_then(|n| n.avg_wait_ms()), before.and_then(|b| b.avg_wait_ms())),
    );
    let worked = tile(
        t,
        "worked",
        "Agents worked",
        now.filter(|n| n.turns > 0).map(|n| span(n.turn_ms)).unwrap_or_else(|| "–".into()),
        match now.map(|n| n.turns) {
            Some(0) | None => "No turns finished".into(),
            Some(1) => "In 1 turn".into(),
            Some(n) => format!("Across {n} turns"),
        },
        longer(now.filter(|n| n.turns > 0).map(|n| n.turn_ms), before.filter(|b| b.turns > 0).map(|b| b.turn_ms)),
    );
    let tiles = row().key("home-tiles").w_full().gap(10.0).flex_wrap().items_stretch().child(sessions).child(prs).child(turn).child(waited).child(worked);
    col().key("home-numbers").w_full().gap(10.0).child(head).child(tiles)
}

/// One number: what it is, the number, what it is made of, and how it compares.
fn tile(t: &Theme, key: &str, title: &str, value: String, detail: String, compare: Option<String>) -> El {
    let mut c = card(t)
        .key(format!("home-tile-{key}"))
        .grow(1.0)
        .min_w(150.0)
        .w(150.0)
        .px(14.0)
        .py(12.0)
        .gap(4.0)
        .label(format!("{title}: {value}. {detail}"))
        .child(t.small(title))
        .child(text(value).font(TextStyle::new(26.0, 600.0).lh(30.0)).color(t.text))
        .child(t.small(detail).wrap_anywhere());
    if let Some(l) = compare {
        c = c.child(t.faint(l).wrap_anywhere());
    }
    c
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
    let c = card(t).key("home-chart").grow(1.5).min_w(300.0).w(300.0).padding(14.0).gap(10.0).child(card_head(t, "Sessions started per day", format!("last {CHART_DAYS} days")));
    let Some(st) = s.stats.as_ref().filter(|x| !x.daily.is_empty()) else {
        return c.child(col().w_full().h(PLOT_H + 30.0).center().child(t.small(if s.stats.is_some() { "No days to show" } else { "Counting…" })));
    };
    let max = st.daily.iter().copied().max().unwrap_or(0);
    let n = st.daily.len();
    let now = now_ms();
    let offset = utc_offset_ms(now);
    let today = day_start(now);
    // The tallest day and today carry their number; the rest say it on hover.
    let tallest = st.daily.iter().position(|v| *v == max && max > 0);
    let mut plot = row().key("home-bars").w_full().h(PLOT_H + 16.0).gap(if n > 20 { 2.0 } else { 6.0 }).items_end().border_sides([0.0, 0.0, 1.0, 0.0], Color::WHITE.alpha(0.12));
    for (i, v) in st.daily.iter().copied().enumerate() {
        let day = today - (n - 1 - i) as i64 * DAY_MS;
        let date = if i + 1 == n { "Today".to_string() } else { day_label(day, offset) };
        let bar = if v == 0 {
            el().w_full().h(2.0).fill(Color::WHITE.alpha(0.18))
        } else {
            el().w_full().h((v as f32 / max as f32 * PLOT_H).max(4.0)).corners([4.0, 4.0, 0.0, 0.0]).fill(t.accent)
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
        if v > 0 && (Some(i) == tallest || i + 1 == n) {
            one = one.child(text(v.to_string()).font(TextStyle::new(10.0, 400.0).lh(12.0)).color(t.text));
        }
        plot = plot.child(one.child(bar));
    }
    let first = today - (n as i64 - 1) * DAY_MS;
    let mut axis = row().w_full().justify_between().child(t.faint(day_label(first, offset)));
    if n >= 7 {
        axis = axis.child(t.faint(day_label(today - (n as i64 / 2) * DAY_MS, offset)));
    }
    c.child(plot).child(axis.child(t.faint("Today")))
}

fn by_agent(s: &App, t: &Theme) -> El {
    let mut c = card(t).key("home-agents").grow(1.0).min_w(220.0).w(220.0).padding(14.0).gap(10.0).child(card_head(t, "By agent", "sessions · average turn".into()));
    let agents = s.stats.as_ref().map(|x| x.agents.as_slice()).unwrap_or_default();
    if agents.is_empty() {
        return c.child(t.small(if s.stats.is_some() { "No sessions in this period" } else { "Counting…" }));
    }
    let most = agents.iter().map(|a| a.sessions).max().unwrap_or(1).max(1);
    for a in agents {
        let avg = if a.turns > 0 { span(a.turn_ms / a.turns as i64) } else { "–".into() };
        let frac = (a.sessions as f32 / most as f32).clamp(0.0, 1.0);
        let mut track = row().w_full().h(6.0).radius(3.0).fill(Color::WHITE.alpha(0.07));
        if a.sessions > 0 {
            track = track.child(el().w_frac(frac).min_w(6.0).h(6.0).radius(3.0).fill(t.accent));
        }
        c = c.child(
            col()
                .key(format!("home-agent-{}", a.agent.as_str()))
                .w_full()
                .gap(5.0)
                .child(row().w_full().gap(8.0).child(t.label(a.agent.display_name()).grow(1.0).truncate()).child(t.small(format!("{} · {avg}", a.sessions))))
                .child(track),
        );
    }
    c
}

fn approvals(s: &App, t: &Theme) -> El {
    let now = s.stats.as_ref().map(|x| &x.now);
    let note = match now {
        Some(n) if n.approvals_answered > 0 => format!("{} asked · {}% approved", n.approvals_asked, (n.approvals_approved as f32 * 100.0 / n.approvals_answered as f32).round() as u32),
        Some(n) => format!("{} asked", n.approvals_asked),
        None => String::new(),
    };
    let mut c = card(t).key("home-approvals").grow(1.0).min_w(220.0).w(220.0).padding(14.0).gap(8.0).child(card_head(t, "Approvals", note));
    let asked = s.stats.as_ref().map(|x| x.asked_most.as_slice()).unwrap_or_default();
    if asked.is_empty() {
        return c.child(t.small(if s.stats.is_some() { "Nothing asked in this period" } else { "Counting…" }));
    }
    c = c.child(t.small("Asked most often"));
    for (i, a) in asked.iter().enumerate() {
        let name = if a.code { text(a.label.clone()).font(TextStyle::new(t.fs_mono_small, 400.0).mono()).color(t.text) } else { t.label(a.label.clone()) };
        c = c.child(row().key(format!("home-asked-{i}")).w_full().gap(8.0).center_y().child(name.grow(1.0).min_w(0.0).truncate()).child(t.small(a.count.to_string())));
    }
    c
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
}
