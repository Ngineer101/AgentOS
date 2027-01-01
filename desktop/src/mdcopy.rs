//! What a reply's Copy buttons put on the clipboard, as the Markdown it was written in: each
//! table, and each section (a heading with everything under it, up to the next heading of
//! its level or above). And what keeps the words of a message of yours on screen when it is
//! drawn as Markdown.
//!
//! Only blocks that start at the left margin count: a table or heading inside a list item or
//! a quote belongs to that block, which Rune's Markdown draws (and keys) as one.

/// A table or a section of a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub kind: Kind,
    /// 0-based ordinal among parts of the same [`Kind`] in document order.
    pub ordinal: usize,
    /// Byte offset of its first line in the reply: what [`rune_kit::Markdown::block_keys`]
    /// names a block by.
    pub at: usize,
    /// Its Markdown, without the blank lines after it.
    pub source: String,
}

impl Part {
    /// Stable cross-platform section/block anchor matching iOS (`"section:0"`, `"table:0"`).
    pub fn anchor(&self) -> String {
        match self.kind {
            Kind::Section => format!("section:{}", self.ordinal),
            Kind::Table => format!("table:{}", self.ordinal),
        }
    }

    /// Short display title for pinning this section or table.
    pub fn pin_title(&self) -> String {
        match self.kind {
            Kind::Section => {
                let first = self.source.lines().next().unwrap_or("").trim();
                let t = first.trim_start_matches('#').trim().replace("**", "").replace('`', "");
                if t.is_empty() { "Pinned section".into() } else { t }
            }
            Kind::Table => {
                let first = self.source.lines().next().unwrap_or("").trim();
                let cols: Vec<&str> = cells(first)
                    .into_iter()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .take(3)
                    .collect();
                if cols.is_empty() {
                    "Pinned table".into()
                } else {
                    format!("Table: {}", cols.join(" · "))
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Table,
    Section,
}

/// A fence's opening: its character and how many of them.
fn fence(line: &str) -> Option<(char, usize)> {
    let l = line.trim_start();
    let c = l.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = l.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// An ATX heading at the left margin: its level.
fn heading(line: &str) -> Option<u8> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[n..];
    ((1..=6).contains(&n) && (rest.is_empty() || rest.starts_with([' ', '\t']))).then_some(n as u8)
}

fn list_item(line: &str) -> bool {
    let l = line.trim_start();
    let digits = l.bytes().take_while(u8::is_ascii_digit).count();
    let after = |n: usize| l[n..].is_empty() || l[n..].starts_with([' ', '\t']);
    (l.starts_with(['-', '*', '+']) && after(1)) || ((1..=9).contains(&digits) && l[digits..].starts_with(['.', ')']) && after(digits + 1))
}

/// A table row's cells: split at each `|` that isn't escaped, without the outer ones.
fn cells(line: &str) -> Vec<&str> {
    let l = line.trim();
    let l = l.strip_prefix('|').unwrap_or(l);
    let l = if l.ends_with('|') && !l.ends_with("\\|") { &l[..l.len() - 1] } else { l };
    let (mut out, mut from, bytes) = (vec![], 0, l.as_bytes());
    for i in 0..bytes.len() {
        if bytes[i] == b'|' && (i == 0 || bytes[i - 1] != b'\\') {
            out.push(&l[from..i]);
            from = i + 1;
        }
    }
    out.push(&l[from..]);
    out
}

/// The row under a table's header (`| --- | :-: |`): how many columns it sets.
fn delimiter(line: &str) -> Option<usize> {
    if !line.contains('-') || !(line.contains('|') || line.trim().starts_with(':') || line.trim().ends_with(':') || line.trim().bytes().all(|b| b == b'-')) {
        return None;
    }
    let c = cells(line);
    c.iter()
        .all(|x| {
            let x = x.trim();
            let x = x.strip_prefix(':').unwrap_or(x);
            let x = x.strip_suffix(':').unwrap_or(x);
            !x.is_empty() && x.bytes().all(|b| b == b'-')
        })
        .then_some(c.len())
}

/// The tables and sections of `src`, in the order they start (a section before the table
/// that starts on the same line can't happen: one line is one or the other).
pub fn parts(src: &str) -> Vec<Part> {
    // Each line with where it starts, without its line ending.
    let mut lines = vec![];
    let mut at = 0;
    for l in src.split_inclusive('\n') {
        lines.push((at, l.trim_end_matches(['\n', '\r'])));
        at += l.len();
    }
    let end_of = |i: usize| lines.get(i).map(|l| l.0).unwrap_or(src.len());
    let mut tables: Vec<(usize, usize)> = vec![]; // line ranges
    let mut headings: Vec<(usize, u8)> = vec![]; // line, level
    let mut open: Option<(char, usize)> = None;
    // The line before belongs to a quote or a list item, whose paragraph the next line may
    // carry on: a table can't start there.
    let mut held = false;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i].1;
        if let Some((c, n)) = open {
            if fence(l).is_some_and(|(c2, n2)| c2 == c && n2 >= n) && l.trim().chars().all(|x| x == c) {
                open = None;
            }
            i += 1;
            continue;
        }
        if let Some(f) = fence(l) {
            open = Some(f);
            held = false;
            i += 1;
            continue;
        }
        if let Some(level) = heading(l) {
            headings.push((i, level));
            held = false;
            i += 1;
            continue;
        }
        let blank = l.trim().is_empty();
        let margin = !l.starts_with([' ', '\t']);
        if margin && !blank && !held && !l.starts_with('>') && !list_item(l) && l.contains('|') {
            if let Some(n) = lines.get(i + 1).filter(|d| !d.1.starts_with([' ', '\t'])).and_then(|d| delimiter(d.1)) {
                if cells(l).len() == n {
                    let mut j = i + 2;
                    while j < lines.len() {
                        let r = lines[j].1;
                        if r.trim().is_empty() || heading(r).is_some() || fence(r).is_some() || r.starts_with('>') || list_item(r) {
                            break;
                        }
                        j += 1;
                    }
                    tables.push((i, j));
                    held = false;
                    i = j;
                    continue;
                }
            }
        }
        held = !blank && (l.starts_with('>') || list_item(l) || !margin || held);
        i += 1;
    }
    let slice = |from: usize, to: usize| src[lines[from].0..end_of(to)].trim_end().to_string();
    let mut out: Vec<Part> = tables
        .iter()
        .enumerate()
        .map(|(ordinal, &(a, b))| Part {
            kind: Kind::Table,
            ordinal,
            at: lines[a].0,
            source: slice(a, b),
        })
        .collect();
    for (n, &(line, level)) in headings.iter().enumerate() {
        let to = headings[n + 1..].iter().find(|h| h.1 <= level).map(|h| h.0).unwrap_or(lines.len());
        out.push(Part {
            kind: Kind::Section,
            ordinal: n,
            at: lines[line].0,
            source: slice(line, to),
        });
    }
    out.sort_by_key(|p| p.at);
    out
}

/// A message of yours, for drawing as Markdown with every word still there. Markdown takes
/// `<div>`, `</b>` or `<!-- x -->` in running text for HTML and draws nothing for it; here the
/// `<` is escaped, so the tag shows as typed. Code (fenced, or between backticks) is left as
/// it is: nothing is lost there, and an escape would show.
pub fn keep_tags(src: &str) -> String {
    if !src.contains('<') {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len() + 8);
    let mut open: Option<(char, usize)> = None;
    for line in src.split_inclusive('\n') {
        if let Some((c, n)) = open {
            if fence(line).is_some_and(|(c2, n2)| c2 == c && n2 >= n) && line.trim().chars().all(|x| x == c) {
                open = None;
            }
            out.push_str(line);
            continue;
        }
        if let Some(f) = fence(line) {
            open = Some(f);
            out.push_str(line);
            continue;
        }
        // Indented by four or more, the line may be code (an escape would show) or part of a
        // list item (a tag would go): an invisible joiner after the `<` is right for both.
        let indented = line.starts_with("    ") || line.starts_with('\t');
        let mut ticks = 0; // the run of backticks that opened the code span we are in
        let mut it = line.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if c == '`' {
                let mut n = 1;
                while it.peek().is_some_and(|x| x.1 == '`') {
                    it.next();
                    n += 1;
                }
                out.push_str(&line[i..i + n]);
                if ticks == 0 {
                    // A span only if the same run closes it later in the line.
                    if has_run(&line[i + n..], n) {
                        ticks = n;
                    }
                } else if ticks == n {
                    ticks = 0;
                }
                continue;
            }
            let tag = c == '<' && ticks == 0 && line[i + 1..].starts_with(|x: char| x.is_ascii_alphabetic() || matches!(x, '/' | '!' | '?'));
            // `<https://…>` and `<me@example.com>` are links, not tags.
            let link = tag && line[i + 1..].split_once('>').is_some_and(|(inside, _)| !inside.contains(char::is_whitespace) && (inside.contains("://") || inside.contains('@') || inside.starts_with("mailto:")));
            match (tag && !link, indented) {
                (true, false) => out.push_str("\\<"),
                (true, true) => out.push_str("<\u{2060}"),
                _ => out.push(c),
            }
        }
    }
    out
}

/// Whether `rest` has a run of exactly `n` backticks.
fn has_run(rest: &str, n: usize) -> bool {
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'`' {
            let from = i;
            while i < b.len() && b[i] == b'`' {
                i += 1;
            }
            if i - from == n {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_kit::markdown::{parse, Block};

    fn kinds(src: &str) -> Vec<(Kind, String)> {
        parts(src).into_iter().map(|p| (p.kind, p.source)).collect()
    }

    #[test]
    fn a_table_is_its_rows_and_a_section_runs_to_the_next_heading_of_its_level() {
        let src = "Intro.\n\n# One\n\ntext\n\n## Inner\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter\n\n# Two\nlast\n";
        assert_eq!(
            kinds(src),
            vec![
                (Kind::Section, "# One\n\ntext\n\n## Inner\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter".to_string()),
                (Kind::Section, "## Inner\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter".to_string()),
                (Kind::Table, "| a | b |\n| --- | ---: |\n| 1 | 2 |".to_string()),
                (Kind::Section, "# Two\nlast".to_string()),
            ]
        );
    }

    #[test]
    fn code_is_not_scanned_and_blocks_inside_lists_and_quotes_are_left_alone() {
        let src = "```md\n# not a heading\n| a |\n|---|\n```\n\n- item\n  # nor this\n\n> q\n| x |\n|---|\n\n#hashtag\n\n| a | b |\n|---|---|---|\n";
        assert_eq!(kinds(src), vec![]);
        // A table right under a paragraph is one; a line without a pipe is still a row of it.
        assert_eq!(kinds("Here:\n| a | b |\n|---|---|\n| 1 | 2 |\ntail\n\nnext"), vec![(Kind::Table, "| a | b |\n|---|---|\n| 1 | 2 |\ntail".to_string())]);
        assert_eq!(kinds("a | b\n--|--\n1 | 2\n# H"), vec![(Kind::Table, "a | b\n--|--\n1 | 2".to_string()), (Kind::Section, "# H".to_string())]);
    }

    /// Where a part starts is where Rune's parser starts a block of that kind, in the same
    /// order: a button never lands on some other block.
    #[test]
    fn the_parts_are_the_parsers_tables_and_headings() {
        for src in [
            "Intro.\n\n# One\n\ntext\n\n## Inner\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter\n\n# Two\nlast\n",
            "Here:\n| a | b |\n|---|---|\n| 1 | 2 |\ntail\n\nnext",
            // (Columns that don't match their header make no table, unless the reply stops there.)
            "```md\n# not a heading\n| a |\n|---|\n```\n\n- item\n  # nor this\n\n> q\n| x |\n|---|\n\n#hashtag\n\n| a | b |\n|---|---|---|\n| 1 | 2 |\n\nend",
            "- item\n\n| a | b |\n|---|---|\n| 1 | 2 |\n# H\ntext\n> q\n| x |\n|---|\n| 1 |\n- li\n| y |\n|---|\n",
            "| a |\n|---|\n| 1 |\n> quote\n\n~~~\n| a |\n|---|\n~~~\n###### six\n####### seven\n",
            "1. one\n| a |\n|---|\n\ntext\n    | a |\n    |---|\n\n| a \\| b |\n|---|\n| `x|y` |\n",
        ] {
            let ours: Vec<Kind> = parts(src).into_iter().map(|p| p.kind).collect();
            let theirs: Vec<Kind> = parse(src)
                .iter()
                .filter_map(|b| match b {
                    Block::Table(_) => Some(Kind::Table),
                    Block::Heading(..) => Some(Kind::Section),
                    _ => None,
                })
                .collect();
            assert_eq!(ours, theirs, "{src:?}");
        }
    }

    #[test]
    fn tags_in_a_message_stay_and_code_is_untouched() {
        assert_eq!(keep_tags("no tags, 1 < 2 and a <3"), "no tags, 1 < 2 and a <3");
        assert_eq!(keep_tags("wrap it in <div> … </div> <!-- x -->"), "wrap it in \\<div> … \\</div> \\<!-- x -->");
        assert_eq!(keep_tags("`Vec<String>` and ``a ` <b>`` then <b>"), "`Vec<String>` and ``a ` <b>`` then \\<b>");
        assert_eq!(keep_tags("a lone ` then <b>"), "a lone ` then \\<b>");
        assert_eq!(keep_tags("```html\n<p>hi</p>\n```\n<p>"), "```html\n<p>hi</p>\n```\n\\<p>");
        assert_eq!(keep_tags("    <p>code or list</p>"), "    <\u{2060}p>code or list<\u{2060}/p>");
        assert_eq!(keep_tags("see <https://example.com/a> or <me@example.com>"), "see <https://example.com/a> or <me@example.com>");
        // As drawn: every tag is in the text.
        let drawn = |src: &str| -> String {
            parse(&keep_tags(src)).iter().map(|b| match b { Block::Para(i) => i.text.replace('\u{2060}', ""), Block::Code(c) => c.replace('\u{2060}', ""), _ => String::new() }).collect()
        };
        assert_eq!(drawn("use <Foo bar=\"1\"> and </Foo> here"), "use <Foo bar=\"1\"> and </Foo> here");
        assert_eq!(drawn("<div>\nblock\n</div>"), "<div> block </div>");
    }
}
