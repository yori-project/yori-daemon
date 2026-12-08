//! Find: what a person looks for in lines of text, and
//! where it is, so every client finds alike (D27). It is given the lines a
//! client already holds (a terminal pane's screen and history, a viewer's
//! file) and asks no daemon: the daemon would look in the very lines the
//! pane holds, and where each person's view is scrolled is their own.
//!
//! Plain text or a regular expression, case ignored unless asked to
//! match it; each line on its own, so `^` and `$` are a line's ends.
//! Matches are byte ranges of their line, in order, at most
//! [`MAX_MATCHES`]; a pattern that matches nothing but an empty string is
//! no match.

use regex::{Regex, RegexBuilder};
use std::ops::Range;

/// The most matches a find keeps: past it, the rest aren't counted.
pub const MAX_MATCHES: usize = 100_000;

/// The most bytes a compiled pattern may take: one bigger is said to be
/// too big rather than built.
const PATTERN_LIMIT: usize = 1 << 20;

/// Whether letters must match in case (the Match case option).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Case {
    /// `needle` finds `Needle` (the default).
    #[default]
    Ignored,
    /// `needle` finds only `needle`.
    Matched,
}

/// How what is typed is read (the Regex option).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Syntax {
    /// As it is: every character stands for itself (the default).
    #[default]
    Text,
    /// A regular expression.
    Regex,
}

/// What a person looks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// What they typed.
    pub text: String,
    /// Whether case must match.
    pub case: Case,
    /// How the text is read.
    pub syntax: Syntax,
}

/// One match: its line, and the byte range of that line it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    /// The line, from 0.
    pub line: usize,
    /// Its first byte in the line.
    pub start: usize,
    /// One past its last byte.
    pub end: usize,
}

/// A query made ready to look for, once, for any number of lines.
#[derive(Debug, Clone)]
pub struct Finder(Regex);

impl Finder {
    /// Make `query` ready, or say what's wrong with its pattern in a few
    /// words (`unclosed group`): a client shows them in place of a count.
    /// Plain text is always ready.
    pub fn new(query: &Query) -> Result<Finder, String> {
        let pattern = match query.syntax {
            Syntax::Text => regex::escape(&query.text),
            Syntax::Regex => query.text.clone(),
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(query.case == Case::Ignored)
            .size_limit(PATTERN_LIMIT)
            .build()
            .map(Finder)
            .map_err(|e| what_is_wrong(&e))
    }

    /// Every match in `lines`, in order, at most [`MAX_MATCHES`].
    pub fn find<S: AsRef<str>>(&self, lines: &[S]) -> Vec<Match> {
        let mut matches = Vec::new();
        for (line, text) in lines.iter().enumerate() {
            let found = self.0.find_iter(text.as_ref()).filter(|m| !m.is_empty());
            for m in found {
                if matches.len() == MAX_MATCHES {
                    return matches;
                }
                matches.push(Match { line, start: m.start(), end: m.end() });
            }
        }
        matches
    }
}

/// The matches on `line`, by their index in `matches` (in line order, as
/// [`Finder::find`] gives them): found by halving, so drawing a row never
/// walks them all.
pub fn on_line(matches: &[Match], line: usize) -> Range<usize> {
    let from = matches.partition_point(|m| m.line < line);
    let to = from + matches[from..].partition_point(|m| m.line == line);
    from..to
}

/// A pattern's error in a few words: its last line (the library's
/// message draws the pattern and a caret above it), without `error: `.
fn what_is_wrong(e: &regex::Error) -> String {
    let message = e.to_string();
    let last = message.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("not a pattern");
    last.trim().trim_start_matches("error: ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str, case: Case, syntax: Syntax) -> Query {
        Query { text: text.into(), case, syntax }
    }

    fn found(query: &Query, lines: &[&str]) -> Vec<(usize, usize, usize)> {
        let finder = Finder::new(query).unwrap();
        finder.find(lines).into_iter().map(|m| (m.line, m.start, m.end)).collect()
    }

    #[test]
    fn text_ignores_case_unless_asked_and_finds_each_match_on_a_line() {
        let lines = ["alpha Needle one", "needle two NEEDLE three", "none"];
        let ignored = query("needle", Case::Ignored, Syntax::Text);
        assert_eq!(found(&ignored, &lines), [(0, 6, 12), (1, 0, 6), (1, 11, 17)]);
        let matched = query("needle", Case::Matched, Syntax::Text);
        assert_eq!(found(&matched, &lines), [(1, 0, 6)]);
        // Plain text stands for itself: a dot is a dot.
        let dot = query("a.b", Case::Ignored, Syntax::Text);
        assert_eq!(found(&dot, &["axb a.b"]), [(0, 4, 7)]);
    }

    #[test]
    fn case_is_ignored_beyond_ascii_with_ranges_of_the_line_as_it_is() {
        // `İ` lowercases to two characters: the range is still the line's own.
        let lines = ["İstanbul ÉCOLE école"];
        let q = query("école", Case::Ignored, Syntax::Text);
        assert_eq!(found(&q, &lines), [(0, 10, 16), (0, 17, 23)]);
        assert_eq!(&lines[0][10..16], "ÉCOLE");
    }

    #[test]
    fn a_regex_matches_each_line_on_its_own_and_empty_matches_are_none() {
        let lines = ["alpha Needle one", "needle two NEEDLE three"];
        let ends = query("(one|three)$", Case::Ignored, Syntax::Regex);
        assert_eq!(found(&ends, &lines), [(0, 13, 16), (1, 18, 23)]);
        let starts = query("^n", Case::Matched, Syntax::Regex);
        assert_eq!(found(&starts, &lines), [(1, 0, 1)]);
        let empty = query("x*", Case::Ignored, Syntax::Regex);
        assert_eq!(found(&empty, &lines), []);
    }

    #[test]
    fn a_broken_pattern_says_whats_wrong_in_a_few_words() {
        let error = Finder::new(&query("(one|three", Case::Ignored, Syntax::Regex)).unwrap_err();
        assert_eq!(error, "unclosed group");
        let error = Finder::new(&query("a{2,1}", Case::Ignored, Syntax::Regex)).unwrap_err();
        assert!(!error.contains('\n') && !error.is_empty(), "{error:?}");
        // The same text as plain text is fine.
        assert!(Finder::new(&query("(one|three", Case::Ignored, Syntax::Text)).is_ok());
    }

    #[test]
    fn matches_stop_at_the_cap_across_lines_and_a_lines_are_found_by_halving() {
        let line = "a".repeat(100);
        let lines = vec![line; 2_000];
        let matches = Finder::new(&query("a", Case::Ignored, Syntax::Text)).unwrap().find(&lines);
        assert_eq!(matches.len(), MAX_MATCHES, "the cap holds over every line, not just one");
        assert_eq!(matches.last().unwrap().line, MAX_MATCHES / 100 - 1);
        assert_eq!(on_line(&matches, 3), 300..400);
        assert_eq!(on_line(&matches, 5_000), MAX_MATCHES..MAX_MATCHES);
        assert!(matches[on_line(&matches, 7)].iter().all(|m| m.line == 7));
    }
}
