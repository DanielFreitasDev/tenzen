//! Syntax highlighting via `syntect`.
//!
//! `SyntaxSet` and `Theme` are loaded once and cached in `OnceLock`s. The
//! per-line `highlight_line` returns a vector of `(Color, String)` chunks
//! the caller composes into `ratatui::text::Span`s.

use std::sync::OnceLock;

use ratatui::style::Color;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme as SynTheme, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static THEME: OnceLock<SynTheme> = OnceLock::new();

fn syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme() -> &'static SynTheme {
    THEME.get_or_init(|| ThemeSet::load_defaults().themes["base16-ocean.dark"].clone())
}

/// A single highlighted run of bytes (color + text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    /// Foreground color computed by syntect (24-bit).
    pub(crate) color: Color,
    /// Substring of the original line carrying this color.
    pub(crate) text: String,
}

/// Highlights `line` using the syntax inferred from `path`'s extension.
/// Returns a single uncolored span when no syntax matches or the
/// highlighter fails. The terminating newline (if any) is stripped from
/// the returned spans.
pub(crate) fn highlight_line(path: &str, line: &str) -> Vec<Span> {
    let ss = syntax_set();
    let ext = path.rsplit('.').next().unwrap_or("");
    let syntax = ss
        .find_syntax_by_extension(ext)
        .unwrap_or_else(|| ss.find_syntax_plain_text());
    let mut h = HighlightLines::new(syntax, theme());
    // syntect wants a `\n`-terminated line; ensure that.
    let with_nl = if line.ends_with('\n') {
        line.to_string()
    } else {
        format!("{line}\n")
    };
    let mut out = Vec::new();
    for one_line in LinesWithEndings::from(&with_nl) {
        match h.highlight_line(one_line, ss) {
            Ok(spans) => {
                for (st, text) in spans {
                    // Strip the trailing newline we added.
                    let mut chunk = text.to_string();
                    while chunk.ends_with('\n') || chunk.ends_with('\r') {
                        chunk.pop();
                    }
                    if !chunk.is_empty() {
                        out.push(Span {
                            color: syntect_to_ratatui(st.foreground),
                            text: chunk,
                        });
                    }
                }
            }
            Err(_) => {
                return vec![Span {
                    color: Color::Reset,
                    text: line.trim_end_matches(['\n', '\r']).to_string(),
                }];
            }
        }
    }
    if out.is_empty() {
        out.push(Span {
            color: Color::Reset,
            text: String::new(),
        });
    }
    out
}

fn syntect_to_ratatui(c: syntect::highlighting::Color) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_file_colorizes_keyword() {
        let spans = highlight_line("main.rs", "fn main() {}");
        // First span is the `fn` keyword — it should NOT be the default
        // Reset color (which signals "no syntax matched").
        assert!(!spans.is_empty());
        assert_ne!(spans[0].color, Color::Reset);
        // Concatenating all spans must reproduce the original line.
        let joined: String = spans.iter().map(|s| s.text.clone()).collect();
        assert_eq!(joined, "fn main() {}");
    }

    #[test]
    fn unknown_extension_returns_plaintext() {
        let spans = highlight_line("notes.xyz", "hello world");
        let joined: String = spans.iter().map(|s| s.text.clone()).collect();
        assert_eq!(joined, "hello world");
    }
}
