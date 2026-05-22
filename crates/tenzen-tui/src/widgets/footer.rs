//! Bottom-line key-hint bar.

use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::theme::Theme;

/// Renders `hint` at the bottom row of `area` with the theme's key-hint
/// style. The caller is expected to have reserved a 1-row chunk for the
/// footer via `Layout::vertical([Min(0), Length(1)])`.
pub(crate) fn render(frame: &mut Frame<'_>, area: Rect, theme: &Theme, hint: &str) {
    let paragraph = Paragraph::new(hint).style(theme.key_hint);
    frame.render_widget(paragraph, area);
}
