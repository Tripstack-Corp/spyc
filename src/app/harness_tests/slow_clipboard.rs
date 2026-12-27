//! "yanked" is said once the clipboard's helper has taken the text, however
//! long that takes, and a helper that never does holds up nothing.
//!
//! Each helper here is a script that does what a file in the test's folder
//! tells it to, so no test measures a time.

use super::*;
use std::path::Path;
use std::time::Duration;

/// Larger than any pipe holds, so a helper has all of it only by reading.
const LARGE: usize = 512 * 1024;

fn run(app: &mut App, effects: Vec<Effect>) {
    use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.run_effects(effects, &mut terminal, &fg);
}

/// An app in a folder of its own, whose clipboard helper is `script`, run there.
fn with_helper(script: &str, test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let stub = dir.join("helper.sh");
    let script = format!("cd '{}'\n{script}\n", dir.display());
    crate::fork_lock::write_file(&stub, script).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        crate::clipboard::with_clipboard_override(&stub, || {
            let mut app = App::test_app(dir.to_path_buf());
            app.view.is_ssh = false;
            test(&mut app, dir);
        });
    });
}

/// `y` in a pager, and `yf` on the list: where each says how it went.
fn copy(app: &mut App, text: &str, in_a_pager: bool) {
    let effect = if in_a_pager {
        app.set_pager(PagerView::new_plain("a.txt", vec!["text".to_owned()]));
        Effect::CopyToPagerClipboard {
            text: text.to_owned(),
            ok_msg: "yanked source to clipboard".to_owned(),
        }
    } else {
        Effect::CopyToClipboard {
            text: text.to_owned(),
            ok: crate::app::effect::ClipMsg::Prompt,
        }
    };
    run(app, vec![effect]);
}

/// What spyc says now, in the pager if one is open.
fn said(app: &App) -> String {
    let pager = app.view.project().pager.as_ref();
    let said = match pager {
        Some(view) => view.flash.as_deref(),
        None => app.flash_text(),
    };
    said.unwrap_or_default().to_owned()
}

fn until_said(app: &mut App, what: &str) {
    crate::patience::until(what, Duration::from_millis(2), || {
        app.apply_clipboard_writes();
        said(app).contains(what)
    });
}

fn until_there(path: &Path) {
    crate::patience::until("the helper", Duration::from_millis(2), || path.exists());
}

/// A helper that is slow to read, as `pbcopy` is on a busy machine, gets all of
/// the text, and only then is it said to be yanked.
#[test]
fn a_slow_helper_gets_the_text_and_yanked_is_said_once_it_has() {
    let slow = "touch up\nwhile [ ! -e go ]; do sleep 0.02; done\ncat > got";
    let mut wrong = Vec::new();
    for in_a_pager in [true, false] {
        for len in [10, LARGE] {
            let text = "x".repeat(len);
            with_helper(slow, |app, dir| {
                copy(app, &text, in_a_pager);
                let case = format!("pager {in_a_pager}, {len} bytes");
                if said(app).contains("yanked") {
                    wrong.push(format!("{case}: yanked before the helper was up"));
                }
                until_there(&dir.join("up"));
                // Longer than a helper was once given.
                std::thread::sleep(Duration::from_millis(400));
                app.apply_clipboard_writes();
                let now = said(app);
                if now.contains("yanked") || now.contains("clipboard:") {
                    wrong.push(format!("{case}: {now:?} before the helper read"));
                }
                std::fs::write(dir.join("go"), "").unwrap();
                if wrong.is_empty() {
                    until_said(app, "yanked");
                    let got = std::fs::read_to_string(dir.join("got")).unwrap();
                    assert!(got == text, "{case}: {} bytes came", got.len());
                }
            });
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
