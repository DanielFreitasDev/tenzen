//! Color palette for the TUI — dark (default) or light.
//!
//! Each screen owns a [`Theme`] (a flat bag of [`Style`]s). The active
//! variant is resolved once when the screen starts via
//! [`Theme::resolve`], which consults `TENZEN_THEME` first and the
//! per-repo `[ui] theme = "..."` setting as fallback.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};

/// Which palette the user wants.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    /// Follow the environment / config; defaults to dark.
    #[default]
    Auto,
    /// Force the dark palette.
    Dark,
    /// Force the light palette.
    Light,
}

impl ThemeMode {
    /// Parses a string like `"dark"`, `"light"`, or `"auto"` (case-insensitive).
    /// Unknown values return `None` so the caller can fall through to a default.
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    /// Stringified form for round-tripping into config.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Returns the next mode in the rotation `Auto → Dark → Light → Auto`.
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Auto => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::Auto,
        }
    }
}

/// Styles for every visual element the TUI renders.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Theme {
    /// Which mode produced this theme. Used by Ctrl+T to rotate.
    pub mode: ThemeMode,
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
    /// Dark palette — terminal-default background. The historical default.
    pub fn dark() -> Self {
        let green = Color::Green;
        let red = Color::Red;
        Self {
            mode: ThemeMode::Dark,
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

    /// Light palette — for terminals running on light backgrounds.
    pub fn light() -> Self {
        // Tuned colors: avoid pure RGB white so the cursor and reverse
        // selection still pop. Use darker variants of green/red so the
        // bold strong variants remain readable on white.
        let green = Color::Rgb(20, 110, 20);
        let red = Color::Rgb(170, 30, 30);
        Self {
            mode: ThemeMode::Light,
            addition: Style::default().fg(green),
            addition_strong: Style::default().fg(green).add_modifier(Modifier::BOLD),
            removal: Style::default().fg(red),
            removal_strong: Style::default().fg(red).add_modifier(Modifier::BOLD),
            context: Style::default().fg(Color::Rgb(40, 40, 40)),
            heading: Style::default()
                .fg(Color::Rgb(0, 0, 0))
                .add_modifier(Modifier::BOLD),
            selection: Style::default()
                .bg(Color::Rgb(220, 220, 230))
                .fg(Color::Rgb(0, 0, 0)),
            gutter: Style::default().fg(Color::Rgb(140, 140, 140)),
            graph: [
                Style::default().fg(Color::Rgb(0, 100, 150)),
                Style::default().fg(Color::Rgb(140, 30, 140)),
                Style::default().fg(Color::Rgb(150, 100, 0)),
                Style::default().fg(Color::Rgb(0, 80, 180)),
                Style::default().fg(Color::Rgb(30, 130, 30)),
                Style::default().fg(Color::Rgb(180, 50, 50)),
            ],
            key_hint: Style::default().fg(Color::Rgb(100, 100, 100)),
            help_panel_bg: Style::default().bg(Color::Rgb(240, 240, 244)),
        }
    }

    /// Returns the palette matching `mode`. `Auto` resolves to dark.
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark | ThemeMode::Auto => Self::dark(),
        }
    }

    /// Resolves the active theme by consulting the environment first
    /// (`TENZEN_THEME`) and falling back to the repo config (`[ui] theme`).
    /// Unknown values default to dark; never errors.
    pub fn resolve(repo_root: Option<&Path>) -> Self {
        let mode = resolve_mode(repo_root);
        Self::for_mode(mode)
    }
}

/// If `key` is `Ctrl+T`, rotate `*theme` to the next mode and persist
/// the choice into `<repo>/.tenzen/config`. Returns `true` if the key
/// was handled.
pub(crate) fn try_handle_toggle(
    key: KeyEvent,
    theme: &mut Theme,
    repo_root: Option<&Path>,
) -> bool {
    let is_ctrl_t = matches!(key.code, KeyCode::Char('t' | 'T'))
        && key.modifiers.contains(KeyModifiers::CONTROL);
    if !is_ctrl_t {
        return false;
    }
    let next = theme.mode.next();
    *theme = Theme::for_mode(next);
    if let Some(root) = repo_root {
        persist_mode(root, next);
    }
    true
}

/// Resolves the active [`ThemeMode`] without instantiating the palette.
/// Used by the rotate-and-persist logic in screen Ctrl+T handlers.
pub(crate) fn resolve_mode(repo_root: Option<&Path>) -> ThemeMode {
    if let Ok(env) = std::env::var("TENZEN_THEME") {
        if let Some(mode) = ThemeMode::parse(&env) {
            return mode;
        }
    }
    if let Some(root) = repo_root {
        if let Some(mode) = read_mode_from_config(root) {
            return mode;
        }
    }
    ThemeMode::Auto
}

/// Persists `mode` into `<repo>/.tenzen/config` under `[ui] theme = "..."`.
/// Best-effort: any I/O error is ignored so the toggle never crashes the TUI.
pub(crate) fn persist_mode(repo_root: &Path, mode: ThemeMode) {
    let path = repo_root.join(".tenzen").join("config");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    text = strip_existing_ui_block(&text);
    if !matches!(mode, ThemeMode::Auto) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("[ui]\ntheme = \"{}\"\n", mode.as_str()));
    }
    let _ = std::fs::write(&path, text);
}

fn read_mode_from_config(repo_root: &Path) -> Option<ThemeMode> {
    let path = repo_root.join(".tenzen").join("config");
    let text = std::fs::read_to_string(&path).ok()?;
    // We only care about the `[ui]` block's `theme = "..."` line; the
    // rest of the config is owned by `RepoConfig` and we don't want a
    // circular dependency on a partial TOML parser. A tiny line-walker
    // is plenty since the file is small.
    let mut in_ui = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_ui = line.eq_ignore_ascii_case("[ui]");
            continue;
        }
        if in_ui {
            if let Some(rest) = line.strip_prefix("theme") {
                let rest = rest.trim_start().strip_prefix('=')?.trim();
                let unquoted = rest.trim_matches(|c| c == '"' || c == '\'');
                return ThemeMode::parse(unquoted);
            }
        }
    }
    None
}

fn strip_existing_ui_block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ui = false;
    for raw in text.lines() {
        let line = raw.trim_start();
        if line.starts_with('[') && line.ends_with(']') {
            in_ui = line.eq_ignore_ascii_case("[ui]");
            if in_ui {
                continue;
            }
        }
        if !in_ui {
            out.push_str(raw);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parse_handles_common_inputs() {
        assert_eq!(ThemeMode::parse("dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::parse("LIGHT"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::parse(""), Some(ThemeMode::Auto));
        assert_eq!(ThemeMode::parse("auto"), Some(ThemeMode::Auto));
        assert_eq!(ThemeMode::parse("nope"), None);
    }

    #[test]
    fn mode_next_rotates() {
        assert_eq!(ThemeMode::Auto.next(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.next(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.next(), ThemeMode::Auto);
    }

    #[test]
    fn light_palette_uses_distinct_colors_from_dark() {
        let d = Theme::dark();
        let l = Theme::light();
        // The selection styles differ (dark uses REVERSED; light uses a
        // background colour), which is the most user-visible diff.
        assert_ne!(d.selection, l.selection);
        assert_ne!(d.help_panel_bg, l.help_panel_bg);
        assert_eq!(d.mode, ThemeMode::Dark);
        assert_eq!(l.mode, ThemeMode::Light);
    }

    #[test]
    fn for_mode_maps_correctly() {
        assert_eq!(Theme::for_mode(ThemeMode::Dark).mode, ThemeMode::Dark);
        assert_eq!(Theme::for_mode(ThemeMode::Light).mode, ThemeMode::Light);
        // Auto resolves to dark when no override is present.
        assert_eq!(Theme::for_mode(ThemeMode::Auto).mode, ThemeMode::Dark);
    }

    #[test]
    fn persist_mode_round_trips_through_config() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        // Seed with an unrelated config so we test that we don't clobber it.
        std::fs::write(
            tmp.path().join(".tenzen").join("config"),
            "[user]\nname = \"Bob\"\n",
        )
        .unwrap();
        persist_mode(tmp.path(), ThemeMode::Light);
        let parsed = read_mode_from_config(tmp.path());
        assert_eq!(parsed, Some(ThemeMode::Light));
        // Setting Auto removes the persisted line.
        persist_mode(tmp.path(), ThemeMode::Auto);
        let parsed2 = read_mode_from_config(tmp.path());
        assert_eq!(parsed2, None);
        let written = std::fs::read_to_string(tmp.path().join(".tenzen").join("config")).unwrap();
        assert!(!written.contains("[ui]"));
        assert!(written.contains("name = \"Bob\""));
    }

    #[test]
    fn read_mode_handles_comments_and_quotes() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        std::fs::write(
            tmp.path().join(".tenzen").join("config"),
            "# leading comment\n[ui]\ntheme = \"light\"\n",
        )
        .unwrap();
        assert_eq!(read_mode_from_config(tmp.path()), Some(ThemeMode::Light));
    }
}
