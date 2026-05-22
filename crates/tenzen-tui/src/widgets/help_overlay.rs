//! `?`-toggled help overlay — centered panel listing keybindings.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::theme::Theme;

/// Renders `lines` inside a centered panel on top of `area`. Caller is
/// responsible for the `Clear` (which we emit first) — this lets the
/// panel sit over whatever the screen had drawn earlier.
pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    title: &str,
    lines: &[&str],
) {
    let width = lines
        .iter()
        .map(|l| l.chars().count() as u16 + 4)
        .max()
        .unwrap_or(40)
        .max(title.chars().count() as u16 + 4);
    let height = lines.len() as u16 + 2;
    let panel = centered_rect(width.min(area.width), height.min(area.height), area);
    let body = lines.join("\n");
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .style(theme.help_panel_bg);
    let paragraph = Paragraph::new(body).block(block);
    frame.render_widget(Clear, panel);
    frame.render_widget(paragraph, panel);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((area.height.saturating_sub(height)) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(area)[1];
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length((area.width.saturating_sub(width)) / 2),
            Constraint::Length(width),
            Constraint::Min(0),
        ])
        .split(vertical)[1]
}
