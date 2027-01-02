//! End-to-end model and headless Rune layout tests for the upgraded desktop file viewer:
//! multi-tab viewing, back/forward history, jump-to-line, image zoom/pan + fullscreen lightbox,
//! SVG / Markdown / Mermaid / CSV / Pretty JSON / Binary hex + external open, fuzzy file filter,
//! Quick Open (`⌘P`/`Ctrl+P`), in-file Find (`⌘F`/`Ctrl+F`), and workspace code search (`grep`).

use super::*;
use crate::commands::{self, Cmd};
use crate::files::{FileFormat, FilesMode, Load, ViewMode};
use crate::look::Look;
use crate::model::PanelTab;
use agenthost_proto::{
    FileSearchMatch, SessionFile, SessionFileSearchResult, SessionFiles, PROTOCOL_VERSION,
};
use rune::{Key, KeyEvent, Mods};

fn setup_files_app(look: Look) -> rune::Runtime<model::App> {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "files").unwrap().1;
    ui.update(move |s, _| {
        s.look = look;
        f(s);
        if let Some(info) = s.info.as_mut() {
            info.protocol_version = PROTOCOL_VERSION;
        }
        s.files_listed(
            "ses_1",
            Ok(SessionFiles {
                files: vec![
                    "README.md".into(),
                    "assets/logo.png".into(),
                    "assets/icon.svg".into(),
                    "docs/arch.mmd".into(),
                    "data/metrics.csv".into(),
                    "config.json".into(),
                    "archive.zip".into(),
                    "src/a/mod.rs".into(),
                    "src/b/mod.rs".into(),
                    "src/net/backoff.rs".into(),
                    "src/net/retry.rs".into(),
                ],
                truncated: false,
            }),
        );
    });
    ui.frame(0.016);
    ui.frame(0.016);
    ui
}

fn click(ui: &mut rune::Runtime<model::App>, key: &str) {
    let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.016);
    ui.frame(0.016);
}

#[test]
fn multi_tab_history_and_jump_to_line() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = setup_files_app(look);

        // Open two files with the same basename plus a third file.
        ui.update(|s, _| {
            s.open_file("src/a/mod.rs");
            s.file_read(
                "ses_1",
                "src/a/mod.rs",
                Ok(SessionFile {
                    path: "src/a/mod.rs".into(),
                    size: 40,
                    text: Some("pub fn a1() {}\npub fn a2() {}\npub fn a3() {}\n".into()),
                    truncated: false,
                    mime: Some("text/plain".into()),
                }),
            );
            s.open_file("src/b/mod.rs");
            s.file_read(
                "ses_1",
                "src/b/mod.rs",
                Ok(SessionFile {
                    path: "src/b/mod.rs".into(),
                    size: 40,
                    text: Some("pub fn b1() {}\npub fn b2() {}\n".into()),
                    truncated: false,
                    mime: Some("text/plain".into()),
                }),
            );
            s.open_file("src/net/backoff.rs");
            s.file_read(
                "ses_1",
                "src/net/backoff.rs",
                Ok(SessionFile {
                    path: "src/net/backoff.rs".into(),
                    size: 140,
                    text: Some(crate::demo::SAMPLE_FILE.into()),
                    truncated: false,
                    mime: Some("text/plain".into()),
                }),
            );
        });
        ui.frame(0.016);
        ui.frame(0.016);

        // Multi-tab strip shows all 3 open tabs and disambiguates `a/mod.rs` vs `b/mod.rs`.
        assert!(ui.find("file-tabs").is_some(), "{look:?}");
        assert!(ui.find("file-tab-0").is_some(), "{look:?}");
        assert!(ui.find("file-tab-1").is_some(), "{look:?}");
        assert!(ui.find("file-tab-2").is_some(), "{look:?}");
        assert!(
            ui.elements().iter().any(|e| e.text.as_deref() == Some("a/mod.rs")),
            "{look:?}: duplicate basenames disambiguated"
        );
        assert!(
            ui.elements().iter().any(|e| e.text.as_deref() == Some("b/mod.rs")),
            "{look:?}: duplicate basenames disambiguated"
        );

        // Back/forward history buttons navigate across opened files.
        assert!(ui.find("file-nav-back").is_some(), "{look:?}");
        click(&mut ui, "file-nav-back");
        assert!(ui_state(&mut ui, |s| s.browse.open().is_some_and(|f| f.path == "src/b/mod.rs")), "{look:?}");
        click(&mut ui, "file-nav-forward");
        assert!(ui_state(&mut ui, |s| s.browse.open().is_some_and(|f| f.path == "src/net/backoff.rs")), "{look:?}");

        // Jump to line (via Ctrl+G / open_goto_line).
        ui.update(|s, tx| commands::run(s, Cmd::GoToLine, tx));
        ui.frame(0.016);
        assert!(ui.find("file-goto-bar").is_some(), "{look:?}");
        ui.update(|s, _| {
            if let Some(o) = s.browse.open_mut() {
                o.goto_input.replace_text("5");
            }
            s.submit_goto_line();
        });
        ui.frame(0.016);
        assert!(ui.find("file-goto-bar").is_none(), "{look:?}");
        assert!(
            ui_state(&mut ui, |s| s.browse.open().and_then(|f| f.highlight_line) == Some(4)),
            "{look:?}: 1-indexed line 5 highlights 0-indexed line 4"
        );

        // Close active tab via Cmd::CloseTab leaves the remaining 2 tabs open.
        ui.update(|s, tx| commands::run(s, Cmd::CloseTab, tx));
        ui.frame(0.016);
        assert!(ui_state(&mut ui, |s| s.browse.tabs.len() == 2 && s.browse.active_tab == Some(1)), "{look:?}");

        // Back to explorer keeps remaining open tabs in the strip & shows recent strip.
        click(&mut ui, "file-back");
        assert!(ui.find("files-tree").is_some() && ui.find("file-tabs").is_some(), "{look:?}");
        assert!(ui.find("files-recent-strip").is_some(), "{look:?}");
    }
}

#[test]
fn rich_formats_render_and_toggle_in_both_looks() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = setup_files_app(look);

        // 1. PNG image via `file_bytes_loaded` + zoom controls + fullscreen lightbox.
        ui.update(|s, _| {
            s.open_file("assets/logo.png");
            s.file_bytes_loaded(
                "ses_1",
                "assets/logo.png",
                Ok(("image/png".into(), crate::brand::APP_ICON_PNG.len() as u64, crate::brand::APP_ICON_PNG.to_vec())),
            );
            if let Some(img) = s.browse.open().and_then(|o| o.image.as_ref()) {
                let _ = img.wait();
            }
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("file-image-view").is_some(), "{look:?}: PNG image view renders");
        assert!(ui.find("file-image-zoom-bar").is_some(), "{look:?}: zoom bar renders");
        assert!(ui.find("file-image-pane").is_some(), "{look:?}: ImagePane renders");

        // Expand into fullscreen lightbox and dismiss with Escape.
        click(&mut ui, "file-image-expand");
        assert!(ui.find("file-image-lightbox").is_some(), "{look:?}: fullscreen lightbox opens");
        ui.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        ui.frame(0.016);
        assert!(ui.find("file-image-lightbox").is_none(), "{look:?}: Escape closes lightbox");

        // 2. SVG: preview + toggle to source.
        ui.update(|s, _| {
            s.open_file("assets/icon.svg");
            s.file_read(
                "ses_1",
                "assets/icon.svg",
                Ok(SessionFile {
                    path: "assets/icon.svg".into(),
                    size: 92,
                    text: Some(r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><circle cx="16" cy="16" r="12" fill="#0a84ff"/></svg>"##.into()),
                    truncated: false,
                    mime: Some("image/svg+xml".into()),
                }),
            );
            if let Some(img) = s.browse.open().and_then(|o| o.image.as_ref()) {
                let _ = img.wait();
            }
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("file-image-view").is_some(), "{look:?}: SVG renders as image preview");
        assert!(ui.find("file-mode-source").is_some(), "{look:?}: SVG has Source toggle");
        click(&mut ui, "file-mode-source");
        assert!(ui.find("file-view").is_some(), "{look:?}: SVG switches to Source");

        // 3. Markdown: preview + toggle to source.
        ui.update(|s, _| {
            s.open_file("README.md");
            s.file_read(
                "ses_1",
                "README.md",
                Ok(SessionFile {
                    path: "README.md".into(),
                    size: 64,
                    text: Some("# AgentOS\n\n> [!NOTE]\n> Fast desktop viewer.\n\n- One\n- Two\n".into()),
                    truncated: false,
                    mime: Some("text/markdown".into()),
                }),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("file-markdown-view").is_some(), "{look:?}: Markdown renders preview");
        click(&mut ui, "file-mode-source");
        assert!(ui.find("file-view").is_some(), "{look:?}: Markdown switches to source");

        // 4. Mermaid: diagram + toggle to source.
        ui.update(|s, _| {
            s.open_file("docs/arch.mmd");
            s.file_read(
                "ses_1",
                "docs/arch.mmd",
                Ok(SessionFile {
                    path: "docs/arch.mmd".into(),
                    size: 40,
                    text: Some("flowchart LR\n  A[Desktop] --> B[Host]\n".into()),
                    truncated: false,
                    mime: Some("text/vnd.mermaid".into()),
                }),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("file-mermaid-view").is_some(), "{look:?}: Mermaid renders diagram");
        assert!(ui.find("file-mermaid-expand").is_some(), "{look:?}: Mermaid has expand button");
        click(&mut ui, "file-mode-source");
        assert!(ui.find("file-view").is_some(), "{look:?}: Mermaid switches to source");

        // 5. CSV: table + toggle to source.
        ui.update(|s, _| {
            s.open_file("data/metrics.csv");
            s.file_read(
                "ses_1",
                "data/metrics.csv",
                Ok(SessionFile {
                    path: "data/metrics.csv".into(),
                    size: 56,
                    text: Some("metric,value,unit\nlatency,12,ms\nmemory,84,MB\n".into()),
                    truncated: false,
                    mime: Some("text/csv".into()),
                }),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("file-csv-view").is_some(), "{look:?}: CSV renders table");
        assert!(ui.find("file-csv-header").is_some(), "{look:?}: CSV renders header");
        click(&mut ui, "file-mode-source");
        assert!(ui.find("file-view").is_some(), "{look:?}: CSV switches to source");

        // 6. Minified JSON: auto-defaults to Pretty mode, toggles to Raw.
        ui.update(|s, _| {
            s.open_file("config.json");
            let mini = r#"{"name":"agenthost","version":"0.1.0","features":["images","search","tabs"],"limits":{"max_tabs":24,"chunk_bytes":524288}}"#;
            s.file_read(
                "ses_1",
                "config.json",
                Ok(SessionFile {
                    path: "config.json".into(),
                    size: mini.len() as u64,
                    text: Some(mini.into()),
                    truncated: false,
                    mime: Some("application/json".into()),
                }),
            );
        });
        ui.frame(0.016);
        assert!(
            ui_state(&mut ui, |s| s.browse.open().is_some_and(|o| o.format == FileFormat::Json
                && o.view_mode == ViewMode::Preview
                && o.active_line_count() > 5)),
            "{look:?}: minified JSON auto-defaults to pretty printed"
        );
        click(&mut ui, "file-mode-source");
        assert!(
            ui_state(&mut ui, |s| s.browse.open().is_some_and(|o| o.view_mode == ViewMode::Source && o.active_line_count() == 1)),
            "{look:?}: toggles back to 1-line raw JSON"
        );

        // 7. Binary file: external opener card + hex preview toggle.
        ui.update(|s, _| {
            s.open_file("archive.zip");
            s.file_read(
                "ses_1",
                "archive.zip",
                Ok(SessionFile {
                    path: "archive.zip".into(),
                    size: 4096,
                    text: None,
                    truncated: false,
                    mime: Some("application/zip".into()),
                }),
            );
            s.file_bytes_loaded(
                "ses_1",
                "archive.zip",
                Ok(("application/zip".into(), 4096, b"PK\x03\x04demo-zip-header".to_vec())),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("file-binary-card").is_some(), "{look:?}: binary card renders");
        assert!(ui.find("file-binary-open").is_some(), "{look:?}: open externally button renders");
        click(&mut ui, "file-binary-hex");
        assert!(ui.find("file-hex-view").is_some(), "{look:?}: hex view renders");
    }
}

#[test]
fn fuzzy_filter_quick_open_in_file_find_and_workspace_grep() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = setup_files_app(look);

        // 1. Fuzzy file filter in the Files tab.
        ui.update(|s, _| {
            s.browse.filter.replace_text("s/n/bk");
            s.apply_file_filter();
        });
        ui.frame(0.016);
        assert!(ui.find("files-fuzzy-list").is_some(), "{look:?}: fuzzy results list shows while filtering");
        assert!(ui.find("files-tree").is_none(), "{look:?}: tree replaced by ranked fuzzy hits while filtering");
        assert!(
            ui_state(&mut ui, |s| s
                .browse
                .filter_hits
                .first()
                .and_then(|h| s.browse.path_index.get(h.path_idx))
                .is_some_and(|e| e.path == "src/net/backoff.rs")),
            "{look:?}: fuzzy subsequence matches src/net/backoff.rs"
        );
        ui.update(|s, _| {
            s.browse.filter.replace_text("");
            s.apply_file_filter();
        });
        ui.frame(0.016);

        // 2. Quick Open (`⌘P` / `Ctrl+P`) with `file:line` jump syntax.
        ui.update(|s, tx| commands::run(s, Cmd::QuickOpen, tx));
        ui.frame(0.016);
        assert!(ui.find("quick-open").is_some(), "{look:?}: Quick Open modal opens");
        ui.update(|s, _| {
            s.browse.quick_open.query.replace_text("backoff:6");
            s.quick_open_run(None);
            s.file_read(
                "ses_1",
                "src/net/backoff.rs",
                Ok(SessionFile {
                    path: "src/net/backoff.rs".into(),
                    size: 140,
                    text: Some(crate::demo::SAMPLE_FILE.into()),
                    truncated: false,
                    mime: Some("text/plain".into()),
                }),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("quick-open").is_none(), "{look:?}: Quick Open closes after pick");
        assert!(
            ui_state(&mut ui, |s| s
                .browse
                .open()
                .is_some_and(|f| f.path == "src/net/backoff.rs" && f.highlight_line == Some(5))),
            "{look:?}: Quick Open `backoff:6` opens backoff.rs at 0-indexed line 5"
        );

        // 3. In-file Find (`⌘F` / `Ctrl+F` while viewing a file).
        ui.update(|s, tx| commands::run(s, Cmd::Search, tx));
        ui.frame(0.016);
        assert!(ui.find("file-find-bar").is_some(), "{look:?}: Cmd::Search opens in-file Find when a file is open");
        ui.update(|s, _| {
            if let Some(o) = s.browse.open_mut() {
                o.find.query.replace_text("Duration");
            }
            s.file_find_changed();
        });
        ui.frame(0.016);
        assert!(
            ui_state(&mut ui, |s| s.browse.open().is_some_and(|o| o.find.matches.len() == 2 && o.find.current == 0)),
            "{look:?}: finds both Duration occurrences"
        );
        click(&mut ui, "file-find-next");
        assert!(
            ui_state(&mut ui, |s| s.browse.open().is_some_and(|o| o.find.current == 1)),
            "{look:?}: next steps to second match"
        );
        ui.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        ui.frame(0.016);
        assert!(ui.find("file-find-bar").is_none(), "{look:?}: Escape closes find bar");

        // 4. Command Palette (`⌘K`) surfaces session files too.
        ui.update(|s, _| {
            s.open_palette();
            s.palette.query.replace_text("metrics.csv");
        });
        assert!(
            ui_state(&mut ui, |s| crate::palette::found(s)
                .iter()
                .any(|it| it.target == crate::palette::Target::File("data/metrics.csv".into()))),
            "{look:?}: Command Palette finds session files"
        );
        ui.update(|s, _| s.close_palette());

        // 5. Workspace code search (`grep`) in Files tab.
        ui.update(|s, tx| commands::run(s, Cmd::SearchFiles, tx));
        ui.frame(0.016);
        assert!(
            ui_state(&mut ui, |s| s.panel_shown() == Some(PanelTab::Files)
                && s.browse.active_tab.is_none()
                && s.browse.mode == FilesMode::Search),
            "{look:?}"
        );
        assert!(ui.find("files-search-input").is_some(), "{look:?}: workspace search input shows");
        ui.update(|s, _| {
            s.browse.search.query.replace_text("Duration");
            s.browse.search.gen = 1;
            s.file_search_loaded(
                "ses_1",
                1,
                Ok(SessionFileSearchResult {
                    query: "Duration".into(),
                    matches: vec![
                        FileSearchMatch {
                            path: "src/net/backoff.rs".into(),
                            line: 5,
                            column: 11,
                            match_start: 6,
                            match_end: 14,
                            text: "base: Duration,".into(),
                        },
                        FileSearchMatch {
                            path: "src/net/backoff.rs".into(),
                            line: 6,
                            column: 10,
                            match_start: 5,
                            match_end: 13,
                            text: "cap: Duration,".into(),
                        },
                    ],
                    truncated: false,
                    elapsed_ms: 4,
                }),
            );
        });
        ui.frame(0.016);
        assert!(ui.find("files-search-results").is_some(), "{look:?}: grouped search results render");
        assert!(ui.find("search-hit-1").is_some(), "{look:?}: individual hit renders");
        // Clicking hit #1 opens `src/net/backoff.rs` straight to line 6 (0-indexed 5).
        click(&mut ui, "search-hit-1");
        assert!(
            ui_state(&mut ui, |s| s
                .browse
                .open()
                .is_some_and(|o| o.path == "src/net/backoff.rs" && o.highlight_line == Some(5) && o.load == Load::Ready)),
            "{look:?}: clicking workspace grep match opens file at exact line"
        );
    }
}
