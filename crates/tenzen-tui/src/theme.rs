//! One fixed dark palette shared across every screen.

use ratatui::style::{Color, Modifier, Style};

/// Styles for every visual element the TUI renders.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Theme {
    /// Diff `+` line — green foreground.
    pub addition: Style,
    /// Word-level emphasis on an addition (bold).
    pub addition_strong: Style,
    /// Diff `-` line — red foreground.
    pub removal: Style,
    /// Word-level emphasis on a removal (bold).
    pub removal_strong: Style,
    /// Diff context line.
    pub context: Style,
    /// Section / hunk header.
    pub heading: Style,
    /// Selected row (reverse video).
    pub selection: Style,
    /// Dim gutter / line-number column.
    pub gutter: Style,
    /// Six rotating lane colors for the commit graph.
    pub graph: [Style; 6],
    /// Footer key-hint text.
    pub key_hint: Style,
    /// Background of the centered help overlay.
    pub help_panel_bg: Style,
}

impl Theme {
    /// The single supported palette — dark, terminal-default background.
    pub fn dark() -> Self {
        let green = Color::Green;
        let red = Color::Red;
        Self {
            addition: Style::default().fg(green),
            addition_strong: Style::default().fg(green).add_modifier(Modifier::BOLD),
            removal: Style::default().fg(red),
            removal_strong: Style::default().fg(red).add_modifier(Modifier::BOLD),
            context: Style::default(),
            heading: Style::default().add_modifier(Modifier::BOLD),
            selection: Style::default().add_modifier(Modifier::REVERSED),
            gutter: Style::default().fg(Color::DarkGray),
            graph: [
                Style::default().fg(Color::Cyan),
                Style::default().fg(Color::Magenta),
                Style::default().fg(Color::Yellow),
                Style::default().fg(Color::LightBlue),
                Style::default().fg(Color::LightGreen),
                Style::default().fg(Color::LightRed),
            ],
            key_hint: Style::default().fg(Color::DarkGray),
            help_panel_bg: Style::default().bg(Color::Rgb(20, 20, 24)),
        }
    }
}
