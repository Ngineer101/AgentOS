//! Markdown styled as you type it in the message box: `**bold**` is bold, `` `code` `` is
//! monospaced, a `> quote` and a `# heading` look like one, and the marks themselves stay,
//! dimmed. Nothing is hidden or moved: the text is exactly what you typed and what is sent.
//!
//! A small scanner of its own, not the parser replies are drawn with: it has to give a
//! style for every byte of half-written Markdown, and the same rules are written again in
//! Swift for the phone (`MarkdownLive` in `ios/AgentHost/Core/MarkdownLive.swift`). Keep the
//! two in step.

use std::ops::Range;

/// How a run of the text is drawn: any of the bits below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style(pub u8);

impl Style {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 1 << 1;
    /// Between backticks.
    pub const CODE: u8 = 1 << 2;
    /// Markdown's own characters (`**`, `` ` ``, `#`, `>`, `-`, a link's address): dimmed.
    pub const MARK: u8 = 1 << 3;
    pub const QUOTE: u8 = 1 << 4;
    /// A link's words.
    pub const LINK: u8 = 1 << 5;
    pub const STRIKE: u8 = 1 << 6;
    /// A line inside a code fence.
    pub const BLOCK: u8 = 1 << 7;

    pub fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

fn space(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// A letter or digit, or part of a character outside ASCII.
fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

fn run(b: &[u8], at: usize, to: usize, c: u8) -> usize {
    b[at..to].iter().take_while(|x| **x == c).count()
}

/// Where a run of exactly `n` backticks starts in `from..to`.
fn closing_ticks(b: &[u8], from: usize, to: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < to {
        if b[i] == b'`' {
            let m = run(b, i, to, b'`');
            if m == n {
                return Some(i);
            }
            i += m;
        } else {
            i += 1;
        }
    }
    None
}

/// Where the run of `n` `c`s that closes emphasis opened before `from` starts: not inside
/// code, not escaped, right after a character that isn't a space, and for `_` not inside a
/// word.
fn closing_emphasis(b: &[u8], from: usize, to: usize, c: u8, n: usize) -> Option<usize> {
    let mut i = from;
    while i < to {
        match b[i] {
            b'\\' => i += 2,
            b'`' => {
                let m = run(b, i, to, b'`');
                i = closing_ticks(b, i + m, to, m).map(|j| j + m).unwrap_or(i + m);
            }
            x if x == c => {
                let m = run(b, i, to, c);
                if m == n && i > from && !space(b[i - 1]) && (c != b'_' || i + m == to || !word(b[i + m])) {
                    return Some(i);
                }
                i += m;
            }
            _ => i += 1,
        }
    }
    None
}

fn add(f: &mut [u8], r: Range<usize>, bits: u8) {
    for x in &mut f[r] {
        *x |= bits;
    }
}

/// Emphasis, code and links in `from..to` of one line, all of it drawn with `base` too.
fn inline(b: &[u8], from: usize, to: usize, base: u8, f: &mut [u8]) {
    add(f, from..to, base);
    let mut i = from;
    while i < to {
        match b[i] {
            b'\\' if i + 1 < to && b[i + 1].is_ascii_punctuation() => {
                add(f, i..i + 1, Style::MARK);
                i += 2;
            }
            b'`' => {
                let n = run(b, i, to, b'`');
                match closing_ticks(b, i + n, to, n) {
                    Some(j) => {
                        add(f, i..i + n, Style::MARK);
                        add(f, i + n..j, Style::CODE);
                        add(f, j..j + n, Style::MARK);
                        i = j + n;
                    }
                    None => i += n,
                }
            }
            c @ (b'*' | b'_' | b'~') => {
                let n = run(b, i, to, c);
                let opens = if c == b'~' { n == 2 } else { n <= 3 } && i + n < to && !space(b[i + n]) && (c != b'_' || i == 0 || !word(b[i - 1]));
                match opens.then(|| closing_emphasis(b, i + n, to, c, n)).flatten() {
                    Some(j) => {
                        let bits = match (c, n) {
                            (b'~', _) => Style::STRIKE,
                            (_, 1) => Style::ITALIC,
                            (_, 2) => Style::BOLD,
                            _ => Style::BOLD | Style::ITALIC,
                        };
                        add(f, i..i + n, Style::MARK);
                        inline(b, i + n, j, bits, f);
                        add(f, j..j + n, Style::MARK);
                        i = j + n;
                    }
                    None => i += n,
                }
            }
            b'[' => {
                // `[words](address)`: the words are the link, the rest is marks.
                let close = (i + 1..to).find(|&j| b[j] == b']' && b[j - 1] != b'\\');
                let end = close.filter(|&j| j + 1 < to && b[j + 1] == b'(').and_then(|j| (j + 2..to).find(|&k| b[k] == b')').map(|k| (j, k)));
                match end {
                    Some((j, k)) if j > i + 1 => {
                        add(f, i..i + 1, Style::MARK);
                        inline(b, i + 1, j, Style::LINK, f);
                        add(f, j..k + 1, Style::MARK);
                        i = k + 1;
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
}

/// One line, `start..end` without its line ending. `fence`: the code fence it is inside.
fn line(b: &[u8], start: usize, end: usize, fence: &mut Option<(u8, usize)>, f: &mut [u8]) {
    let mut i = start + b[start..end].iter().take_while(|c| space(**c)).count();
    let ticks = if i < end && matches!(b[i], b'`' | b'~') { run(b, i, end, b[i]) } else { 0 };
    if let Some((c, n)) = *fence {
        // Its closing fence: the same character, at least as many, and nothing else.
        if ticks >= n && b[i] == c && b[i + ticks..end].iter().all(|x| space(*x)) {
            *fence = None;
            add(f, start..end, Style::MARK);
        } else {
            add(f, start..end, Style::BLOCK);
        }
        return;
    }
    if ticks >= 3 {
        *fence = Some((b[i], ticks));
        add(f, start..end, Style::MARK);
        return;
    }
    let mut base = 0;
    while i < end && b[i] == b'>' {
        add(f, i..i + 1, Style::MARK);
        base |= Style::QUOTE;
        i += 1;
        i += b[i..end].iter().take_while(|c| space(**c)).count();
    }
    let hashes = run(b, i, end, b'#');
    let digits = b[i..end].iter().take_while(|c| c.is_ascii_digit()).count();
    let then_space = |at: usize| at < end && space(b[at]);
    if (1..=6).contains(&hashes) && (i + hashes == end || then_space(i + hashes)) {
        add(f, i..i + hashes, Style::MARK);
        base |= Style::BOLD;
        i += hashes;
    } else {
        // A list item's marker, and a task's box after it.
        let marker = if i < end && matches!(b[i], b'-' | b'*' | b'+') && then_space(i + 1) {
            1
        } else if (1..=9).contains(&digits) && i + digits < end && matches!(b[i + digits], b'.' | b')') && then_space(i + digits + 1) {
            digits + 1
        } else {
            0
        };
        if marker > 0 {
            add(f, i..i + marker, Style::MARK);
            i += marker + 1;
            if i + 3 <= end && b[i] == b'[' && matches!(b[i + 1], b' ' | b'x' | b'X') && b[i + 2] == b']' && (i + 3 == end || space(b[i + 3])) {
                add(f, i..i + 3, Style::MARK);
                i += 3;
            }
        }
    }
    inline(b, i.min(end), end, base, f);
}

/// The styled runs of `src`, in order, without the plain ones: byte ranges that begin and
/// end between characters.
pub fn runs(src: &str) -> Vec<(Range<usize>, Style)> {
    let b = src.as_bytes();
    let mut f = vec![0u8; b.len()];
    let mut fence = None;
    let mut at = 0;
    for l in src.split_inclusive('\n') {
        let end = at + l.trim_end_matches(['\n', '\r']).len();
        line(b, at, end, &mut fence, &mut f);
        at += l.len();
    }
    let mut out = vec![];
    let mut i = 0;
    while i < f.len() {
        let j = i + f[i..].iter().take_while(|x| **x == f[i]).count();
        if f[i] != 0 {
            out.push((i..j, Style(f[i])));
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each styled run as its text and its bits' letters: `B`old, `I`talic, `C`ode,
    /// `m`ark, `Q`uote, `L`ink, `S`trike, fenced `K`ode.
    fn seen(src: &str) -> Vec<(String, String)> {
        runs(src)
            .into_iter()
            .map(|(r, s)| {
                let bits = [(Style::BOLD, 'B'), (Style::ITALIC, 'I'), (Style::CODE, 'C'), (Style::MARK, 'm'), (Style::QUOTE, 'Q'), (Style::LINK, 'L'), (Style::STRIKE, 'S'), (Style::BLOCK, 'K')];
                (src[r].to_string(), bits.iter().filter(|(b, _)| s.has(*b)).map(|(_, c)| *c).collect())
            })
            .collect()
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn emphasis_code_and_links_are_styled_with_their_marks_dimmed() {
        assert_eq!(seen("a **bold** and *it* `x*y` ~~no~~"), pairs(&[("**", "m"), ("bold", "B"), ("**", "m"), ("*", "m"), ("it", "I"), ("*", "m"), ("`", "m"), ("x*y", "C"), ("`", "m"), ("~~", "m"), ("no", "S"), ("~~", "m")]));
        assert_eq!(seen("**a _b_**"), pairs(&[("**", "m"), ("a ", "B"), ("_", "Bm"), ("b", "BI"), ("_", "Bm"), ("**", "m")]));
        assert_eq!(seen("see [the docs](https://x.dev/a_b) now"), pairs(&[("[", "m"), ("the docs", "L"), ("](https://x.dev/a_b)", "m")]));
        assert_eq!(seen("***both***"), pairs(&[("***", "m"), ("both", "BI"), ("***", "m")]));
    }

    #[test]
    fn half_written_and_everyday_text_is_left_alone() {
        for plain in ["", "plain words", "an open **bold", "a lone ` tick", "2 * 3 * 4", "snake_case_name", "a*", "[not a link] (x)", "5 ~ 6 ~~", "****"] {
            assert_eq!(seen(plain), vec![], "{plain:?}");
        }
        // As Markdown has it (and as the sent message will show it): this one is bold.
        assert_eq!(seen("__init__.py"), pairs(&[("__", "m"), ("init", "B"), ("__", "m")]));
        // An escaped mark is not one.
        assert_eq!(seen("\\*not\\*"), pairs(&[("\\", "m"), ("\\", "m")]));
        // Emphasis doesn't reach across lines, and what a character outside ASCII is next to is a word.
        assert_eq!(seen("*a\nb*"), vec![]);
        assert_eq!(seen("é_x_ **é**"), pairs(&[("**", "m"), ("é", "B"), ("**", "m")]));
    }

    #[test]
    fn lines_that_start_a_block_are_styled_as_one() {
        assert_eq!(seen("# Title *x*"), pairs(&[("#", "m"), (" Title ", "B"), ("*", "Bm"), ("x", "BI"), ("*", "Bm")]));
        assert_eq!(seen("#hashtag"), vec![]);
        assert_eq!(seen("> quoted `c`\nnot"), pairs(&[(">", "m"), ("quoted ", "Q"), ("`", "mQ"), ("c", "CQ"), ("`", "mQ")]));
        assert_eq!(seen("- one\n12. two\n* [x] done\n-not"), pairs(&[("-", "m"), ("12.", "m"), ("*", "m"), ("[x]", "m")]));
        assert_eq!(seen("```rust\nlet a = **b**;\n```\nafter **x**"), pairs(&[("```rust", "m"), ("let a = **b**;", "K"), ("```", "m"), ("**", "m"), ("x", "B"), ("**", "m")]));
        // A fence still open styles what follows as code.
        assert_eq!(seen("~~~\n# code"), pairs(&[("~~~", "m"), ("# code", "K")]));
    }

    /// Runs never split a character, whatever is typed.
    #[test]
    fn runs_begin_and_end_between_characters() {
        let src = "héllo **wörld** `ça` > é\n> “quote” _ünï_ [lïnk](ü) ~~é~~ \\é *\n```\né\n";
        for end in 0..=src.len() {
            if !src.is_char_boundary(end) {
                continue;
            }
            for (r, _) in runs(&src[..end]) {
                assert!(src.is_char_boundary(r.start) && src.is_char_boundary(r.end) && r.end <= end, "{r:?} in {:?}", &src[..end]);
            }
        }
    }
}
