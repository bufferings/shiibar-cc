//! The excerpt of a search result (DESIGN.md §4.6 "search", §9): one
//! plain-text line of the messages around the latest occurrence of a query
//! term, so a list row can show where the conversation matched.
//!
//! - The latest occurrence: the message with the highest sequence number
//!   whose plain text holds any term, and in it the occurrence that starts
//!   last (any term).
//! - Plain text: Claude's messages lose their Markdown syntax (the
//!   constructs the conversation pane renders, plus block quotes and
//!   rules); a human message is kept as it is (the pane shows it
//!   unrendered). Every run of whitespace, newlines included, becomes one
//!   space.
//! - Matching: case-insensitive (Unicode lowercase on both sides) partial
//!   match on the NFC text — the corpus is stored NFC and the terms are NFC
//!   after `parse_query`.
//! - The cut: up to `EXCERPT_LEAD_CHARS` characters before the occurrence,
//!   moved forward past the first space in them so no word is cut in two;
//!   when that keeps fewer than `EXCERPT_MIN_LEAD_CHARS` characters before
//!   the occurrence, or the lead has no space, exactly
//!   `EXCERPT_FALLBACK_LEAD_CHARS` characters instead. Then
//!   `EXCERPT_MAX_CHARS` characters from that start. A cut at either end
//!   shows as `…` there.

/// §9: the most characters kept before the occurrence.
pub const EXCERPT_LEAD_CHARS: usize = 20;
/// §9: when starting after the first space would keep fewer characters
/// than this before the occurrence (or the lead has no space)...
pub const EXCERPT_MIN_LEAD_CHARS: usize = 6;
/// §9: ...exactly this many characters before the occurrence are kept.
pub const EXCERPT_FALLBACK_LEAD_CHARS: usize = 12;
/// §9: the most characters in the excerpt, from its start (the ellipses not
/// counted). An occurrence longer than that is kept whole.
pub const EXCERPT_MAX_CHARS: usize = 160;

const ELLIPSIS: char = '\u{2026}';

/// One message that may hold a term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub seq: i64,
    pub role: String,
    pub text: String,
}

/// The excerpt of the latest occurrence of any of `terms` in `candidates`
/// (in any order); None when no plain text holds a term.
pub fn excerpt(candidates: &[Candidate], terms: &[String]) -> Option<String> {
    let mut ordered: Vec<&Candidate> = candidates.iter().collect();
    ordered.sort_by_key(|c| std::cmp::Reverse(c.seq));
    ordered.into_iter().find_map(|candidate| {
        let plain: Vec<char> = plain_text(&candidate.role, &candidate.text).chars().collect();
        let (start, end) = last_occurrence(&plain, terms)?;
        Some(cut(&plain, start, end))
    })
}

/// The message as one line of plain text (see the module comment).
pub fn plain_text(role: &str, text: &str) -> String {
    search_text(role, text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text the search matches (DESIGN.md 4.6 "search"): Claude's messages
/// without their Markdown syntax, other messages as written. Line breaks
/// are kept.
pub fn search_text(role: &str, text: &str) -> String {
    if role == "assistant" {
        strip_markdown(text)
    } else {
        text.to_string()
    }
}

/// `(start, end)` in characters of the occurrence of any term that starts
/// last in `text` (the longer one on a tie).
fn last_occurrence(text: &[char], terms: &[String]) -> Option<(usize, usize)> {
    // Lowercase each character, remembering which original character each
    // lowered one came from (lowercasing can change the length).
    let mut lowered: Vec<char> = Vec::with_capacity(text.len());
    let mut origin: Vec<usize> = Vec::with_capacity(text.len());
    for (index, c) in text.iter().enumerate() {
        for l in c.to_lowercase() {
            lowered.push(l);
            origin.push(index);
        }
    }
    let mut best: Option<(usize, usize)> = None;
    for term in terms {
        let needle: Vec<char> = term.chars().flat_map(char::to_lowercase).collect();
        if needle.is_empty() || needle.len() > lowered.len() {
            continue;
        }
        let Some(at) = (0..=lowered.len() - needle.len())
            .rev()
            .find(|&i| lowered[i..i + needle.len()] == needle[..])
        else {
            continue;
        };
        let start = origin[at];
        let end = origin[at + needle.len() - 1] + 1;
        if best.is_none_or(|(s, e)| start > s || (start == s && end > e)) {
            best = Some((start, end));
        }
    }
    best
}

fn cut(text: &[char], start: usize, end: usize) -> String {
    let mut from = start.saturating_sub(EXCERPT_LEAD_CHARS);
    if from > 0 {
        // Start after the first space in the kept lead, so the excerpt does
        // not begin in the middle of a word — unless that leaves too little
        // before the occurrence (text without spaces, such as Japanese, or
        // a space right before it): then keep a fixed number of characters.
        let after_space = text[from..start]
            .iter()
            .position(|c| *c == ' ')
            .map(|space| from + space + 1);
        from = match after_space {
            Some(at) if start - at >= EXCERPT_MIN_LEAD_CHARS => at,
            _ => start.saturating_sub(EXCERPT_FALLBACK_LEAD_CHARS),
        };
    }
    let to = (from + EXCERPT_MAX_CHARS).max(end).min(text.len());
    let mut out = String::new();
    if from > 0 {
        out.push(ELLIPSIS);
    }
    out.extend(&text[from..to]);
    if to < text.len() {
        out.push(ELLIPSIS);
    }
    out
}

/// Remove the Markdown syntax of Claude's message, keeping its visible
/// text: fences and their info strings, table separator rows and rules
/// are dropped; heading marks, block quote marks and list markers are
/// removed from the line start; table pipes become spaces; inline code
/// keeps its content without the backticks; links and images keep their
/// text; paired emphasis and strikethrough marks are removed. Anything
/// unpaired or ambiguous stays as written.
pub fn strip_markdown(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            lines.push(line.to_string());
            continue;
        }
        if is_table_separator(trimmed) || is_rule(trimmed) {
            continue;
        }
        let body = strip_line_start(trimmed);
        let body = if body.starts_with('|') {
            body.replace('|', " ")
        } else {
            body.to_string()
        };
        lines.push(strip_inline(&body));
    }
    lines.join("\n")
}

fn strip_line_start(line: &str) -> &str {
    let mut rest = line;
    // Block quote marks, nested ones included.
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.trim_start();
    }
    // A heading: 1 to 6 `#` and a space (or nothing else).
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        let after = &rest[hashes..];
        if after.is_empty() || after.starts_with(' ') {
            return after.trim_start();
        }
    }
    // A list item: `-`, `*`, `+`, or digits with `.` or `)`, then a space;
    // a task box after it goes too.
    let marker_len = if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        Some(2)
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let after = &rest[digits..];
        (digits > 0 && (after.starts_with(". ") || after.starts_with(") "))).then_some(digits + 2)
    };
    if let Some(len) = marker_len {
        rest = rest[len..].trim_start();
        for task in ["[ ] ", "[x] ", "[X] "] {
            if let Some(after) = rest.strip_prefix(task) {
                rest = after;
            }
        }
    }
    rest
}

fn is_table_separator(line: &str) -> bool {
    line.contains('-')
        && line.contains('|')
        && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && ["-", "*", "_"].iter().any(|mark| compact.chars().all(|c| c.to_string() == *mark))
}

/// Inline syntax of one line (see `strip_markdown`). Code spans are taken
/// first, so the syntax inside them stays literal.
fn strip_inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            let run = chars[i..].iter().take_while(|c| **c == '`').count();
            let closing = find_backtick_run(&chars, i + run, run);
            if let Some(close) = closing {
                out.push_str(&strip_links_and_emphasis(&plain));
                plain.clear();
                out.extend(&chars[i + run..close]);
                i = close + run;
                continue;
            }
            plain.extend(&chars[i..i + run]);
            i += run;
            continue;
        }
        plain.push(chars[i]);
        i += 1;
    }
    out.push_str(&strip_links_and_emphasis(&plain));
    out
}

fn find_backtick_run(chars: &[char], from: usize, run: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '`' {
            let len = chars[i..].iter().take_while(|c| **c == '`').count();
            if len == run {
                return Some(i);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

fn strip_links_and_emphasis(text: &str) -> String {
    strip_emphasis(&strip_links(text))
}

/// `[text](url)` -> `text`, `![alt](url)` -> `alt`.
fn strip_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let image = chars[i] == '!' && chars.get(i + 1) == Some(&'[');
        let open = if image { i + 1 } else { i };
        if chars[open] == '['
            && let Some(close) = chars[open + 1..].iter().position(|c| *c == ']').map(|p| open + 1 + p)
            && chars.get(close + 1) == Some(&'(')
            && let Some(end) = chars[close + 2..].iter().position(|c| *c == ')').map(|p| close + 2 + p)
        {
            out.extend(&chars[open + 1..close]);
            i = end + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Remove paired runs of `*`, `_` and `~` that open and close emphasis or
/// strikethrough. A run opens when the character after it is not
/// whitespace and closes when the character before it is not whitespace;
/// `_` also needs no letter or digit outside it (so `snake_case` stays).
/// Closers pair with the nearest open run of the same character and
/// length.
fn strip_emphasis(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    struct Run {
        start: usize,
        len: usize,
        mark: char,
        can_open: bool,
        can_close: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '*' | '_' | '~') {
            let len = chars[i..].iter().take_while(|x| **x == c).count();
            let before = i.checked_sub(1).map(|b| chars[b]);
            let after = chars.get(i + len).copied();
            let mut can_open = after.is_some_and(|a| !a.is_whitespace());
            let mut can_close = before.is_some_and(|b| !b.is_whitespace());
            if c == '_' {
                can_open &= !before.is_some_and(char::is_alphanumeric);
                can_close &= !after.is_some_and(char::is_alphanumeric);
            }
            if c == '~' && len != 2 {
                can_open = false;
                can_close = false;
            }
            runs.push(Run { start: i, len, mark: c, can_open, can_close });
            i += len;
        } else {
            i += 1;
        }
    }
    let mut removed = vec![false; chars.len()];
    let mut open: Vec<usize> = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        if run.can_close
            && let Some(pos) = open
                .iter()
                .rposition(|&o| runs[o].mark == run.mark && runs[o].len == run.len)
        {
            let opener = &runs[open[pos]];
            for r in [opener, run] {
                removed[r.start..r.start + r.len].iter_mut().for_each(|x| *x = true);
            }
            open.truncate(pos);
            continue;
        }
        if run.can_open {
            open.push(index);
        }
    }
    chars
        .iter()
        .zip(removed)
        .filter(|(_, gone)| !gone)
        .map(|(c, _)| *c)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(seq: i64, role: &str, text: &str) -> Candidate {
        Candidate { seq, role: role.to_string(), text: text.to_string() }
    }

    fn terms(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn the_latest_message_with_a_match_wins_whatever_the_order_given() {
        let candidates = [
            candidate(3, "user", "needle in the newest"),
            candidate(1, "user", "needle in the oldest"),
            candidate(2, "assistant", "needle in the middle"),
        ];
        assert_eq!(excerpt(&candidates, &terms(&["needle"])).as_deref(), Some("needle in the newest"));
    }

    #[test]
    fn the_last_occurrence_of_any_term_in_the_message_is_the_one_shown() {
        let text = "alpha comes first, then a long stretch of words, and at last beta near the end";
        let candidates = [candidate(0, "user", text)];
        let shown = excerpt(&candidates, &terms(&["alpha", "beta"])).unwrap();
        assert_eq!(shown, "\u{2026}words, and at last beta near the end");
    }

    #[test]
    fn matching_ignores_case() {
        let candidates = [candidate(0, "user", "The NEEDLE is here")];
        assert_eq!(excerpt(&candidates, &terms(&["needle"])).as_deref(), Some("The NEEDLE is here"));
    }

    #[test]
    fn no_plain_text_match_is_no_excerpt() {
        // The term is only in the Markdown syntax, which the plain text
        // drops.
        let candidates = [candidate(0, "assistant", "see [the docs](https://example.invalid/needle)")];
        assert_eq!(excerpt(&candidates, &terms(&["needle"])), None);
        assert_eq!(excerpt(&[], &terms(&["needle"])), None);
    }

    #[test]
    fn a_cut_start_shows_an_ellipsis_and_does_not_split_a_word() {
        let text = "0123456789 abcdefghij klmnopqrst uvwxyz needle tail";
        let shown = excerpt(&[candidate(0, "user", text)], &terms(&["needle"])).unwrap();
        // 20 characters before `needle` start inside `abcdefghij`; the
        // excerpt starts at the next word.
        assert_eq!(shown, "\u{2026}klmnopqrst uvwxyz needle tail");
    }

    #[test]
    fn a_cut_lead_without_a_space_keeps_the_fallback_lead() {
        let text = format!("{}needle", "x".repeat(30));
        let shown = excerpt(&[candidate(0, "user", &text)], &terms(&["needle"])).unwrap();
        assert_eq!(shown, format!("\u{2026}{}needle", "x".repeat(EXCERPT_FALLBACK_LEAD_CHARS)));
    }

    #[test]
    fn japanese_text_with_a_space_only_right_before_the_match_keeps_the_fallback_lead() {
        // "The menu list got long, so I want to filter tasks by tag" in
        // Japanese (escapes keep the source ASCII): the only space in the
        // lead is right before `tag`, which would leave nothing before it.
        let text = "\u{30e1}\u{30cb}\u{30e5}\u{30fc}\u{306e}\u{4e00}\u{89a7}\u{304c}\u{9577}\u{304f}\u{306a}\u{3063}\u{3066}\u{304d}\u{305f}\u{306e}\u{3067}\u{3001}\u{30bf}\u{30b9}\u{30af}\u{3092} tag \u{3067}\u{7d5e}\u{308a}\u{8fbc}\u{307f}\u{305f}\u{3044}";
        let shown = excerpt(&[candidate(0, "user", text)], &terms(&["tag"])).unwrap();
        let lead: String = "\u{3063}\u{3066}\u{304d}\u{305f}\u{306e}\u{3067}\u{3001}\u{30bf}\u{30b9}\u{30af}\u{3092} ".into();
        assert_eq!(lead.chars().count(), EXCERPT_FALLBACK_LEAD_CHARS);
        assert!(shown.starts_with(&format!("\u{2026}{lead}tag ")), "{shown}");
    }

    #[test]
    fn a_space_right_before_the_match_in_a_spaceless_lead_keeps_the_fallback_lead() {
        let text = format!("{} needle", "y".repeat(25));
        let shown = excerpt(&[candidate(0, "user", &text)], &terms(&["needle"])).unwrap();
        assert_eq!(shown, format!("\u{2026}{} needle", "y".repeat(EXCERPT_FALLBACK_LEAD_CHARS - 1)));
    }

    #[test]
    fn an_english_lead_starts_at_a_word_boundary() {
        let text = "Yes. Add a tag field to each task, then filter the menubar menu";
        let shown = excerpt(&[candidate(0, "user", text)], &terms(&["menubar"])).unwrap();
        assert_eq!(shown, "\u{2026}then filter the menubar menu");
    }

    #[test]
    fn a_match_near_the_start_keeps_the_text_before_it_without_an_ellipsis() {
        let shown = excerpt(&[candidate(0, "user", "short lead needle")], &terms(&["needle"])).unwrap();
        assert_eq!(shown, "short lead needle");
    }

    #[test]
    fn a_long_text_is_cut_at_the_maximum_with_an_ellipsis() {
        let text = format!("needle {}", "x".repeat(400));
        let shown = excerpt(&[candidate(0, "user", &text)], &terms(&["needle"])).unwrap();
        assert_eq!(shown.chars().count(), EXCERPT_MAX_CHARS + 1);
        assert!(shown.starts_with("needle "));
        assert!(shown.ends_with('\u{2026}'));
    }

    #[test]
    fn newlines_and_runs_of_whitespace_become_one_space() {
        let shown = excerpt(&[candidate(0, "user", "first line\n\n  needle\tthere")], &terms(&["needle"])).unwrap();
        assert_eq!(shown, "first line needle there");
    }

    #[test]
    fn claudes_markdown_is_stripped() {
        let text = "## Heading\n\n- **bold** item with `code`\n1. [link text](https://example.invalid/) and _emph_\n\n```rust\nlet needle = 1;\n```\n\n| a | b |\n|---|---|\n| c | d |\n> quoted ~~gone~~ text\n---\nsnake_case_name stays";
        assert_eq!(
            plain_text("assistant", text),
            "Heading bold item with code link text and emph let needle = 1; a b c d quoted gone text snake_case_name stays"
        );
    }

    #[test]
    fn a_human_message_keeps_its_characters() {
        assert_eq!(plain_text("user", "**not rendered**\n# here"), "**not rendered** # here");
    }

    #[test]
    fn unpaired_and_spaced_marks_stay() {
        assert_eq!(strip_markdown("2 * 3 = 6 and a lone *star"), "2 * 3 = 6 and a lone *star");
        assert_eq!(strip_markdown("*one* and **two**"), "one and two");
    }

    #[test]
    fn a_multibyte_term_is_found_by_characters() {
        // "search" in kanji, written as escapes to keep the source ASCII.
        let text = "\u{4f1a}\u{8a71}\u{3092}\u{691c}\u{7d22}\u{3059}\u{308b}";
        let shown = excerpt(&[candidate(0, "user", text)], &terms(&["\u{691c}\u{7d22}"])).unwrap();
        assert_eq!(shown, text);
    }

    #[test]
    fn lowercasing_that_changes_the_length_maps_back_to_the_original_characters() {
        // U+0130 lowercases to two characters.
        let text = "\u{130}stanbul needle";
        let shown = excerpt(&[candidate(0, "user", text)], &terms(&["needle"])).unwrap();
        assert_eq!(shown, text);
    }
}
