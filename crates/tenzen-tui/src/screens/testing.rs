//! Test helpers shared across screen-level unit tests.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use tempfile::TempDir;
use tenzen_core::{Identity, ObjectId, Repository};
use tenzen_oplog::{OpKind, Oplog};

use crate::app::App;

/// Creates a fresh Tenzen repository in a tempdir.
pub(crate) fn make_repo() -> (TempDir, Repository) {
    let tmp = TempDir::new().unwrap();
    let repo = Repository::init(tmp.path()).unwrap();
    (tmp, repo)
}

/// Deterministic identity for commit fixtures.
pub(crate) fn identity() -> Identity {
    Identity::with_time("Test".to_string(), "t@example.com".to_string(), 0)
}

/// Writes `body` to `name` (relative to the repo root), stages it,
/// and creates a commit with `msg`. Records matching `Stage` and
/// `Commit` entries in the oplog so screens that read it see something.
pub(crate) fn stage_commit(repo: &Repository, name: &str, body: &[u8], msg: &str) -> ObjectId {
    let file = repo.root().join(name);
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(&file, body).unwrap();
    // Stage + record.
    {
        let mut oplog = Oplog::open(repo).unwrap();
        let before = repo.snapshot_state().unwrap();
        repo.stage(&[file.as_path()]).unwrap();
        let after = repo.snapshot_state().unwrap();
        oplog
            .record(
                OpKind::Stage {
                    paths: vec![name.to_string()],
                },
                format!("stage {name}"),
                None,
                before,
                after,
            )
            .unwrap();
    }
    // Commit + record.
    let mut oplog = Oplog::open(repo).unwrap();
    let before = repo.snapshot_state().unwrap();
    let oid = repo.commit(msg, &identity()).unwrap();
    let after = repo.snapshot_state().unwrap();
    oplog
        .record(
            OpKind::Commit {
                oid,
                message: msg.to_string(),
            },
            format!("commit \"{msg}\""),
            None,
            before,
            after,
        )
        .unwrap();
    oid
}

/// Writes `body` to `name` without staging or committing it.
pub(crate) fn write_file(repo: &Repository, name: &str, body: &[u8]) {
    let file = repo.root().join(name);
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(&file, body).unwrap();
}

/// Builds a `KeyCode::Char` event without modifiers.
pub(crate) fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Builds a character key event.
pub(crate) fn key_char(c: char) -> Event {
    key(KeyCode::Char(c))
}

/// Renders one frame of `app` against a [`TestBackend`] of the given
/// size and returns the resulting cell buffer.
pub(crate) fn render(app: &mut impl App, w: u16, h: u16) -> Buffer {
    let backend = TestBackend::new(w, h);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.draw(f)).unwrap();
    terminal.backend().buffer().clone()
}

/// Concatenates every cell of `buf` into a `String`, joining rows with
/// `'\n'`. Style information is dropped; intended for substring
/// assertions ("does the rendered output contain X?").
pub(crate) fn buf_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}
