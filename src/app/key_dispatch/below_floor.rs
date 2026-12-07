//! Input from the terminal: its keys, pastes and mouse events, dispatched
//! from one place, [`App::handle_input`].

use anyhow::Result;
use crossterm::event::Event;

use super::super::{App, Effect};

impl App {
    /// A key, paste or mouse event from the terminal.
    pub(in crate::app) fn handle_input(&mut self, event: Event) -> Result<Vec<Effect>> {
        match event {
            Event::Key(key) => self.handle_key(key),
            Event::Paste(text) => Ok(self.handle_paste(text)),
            Event::Mouse(mouse) => Ok(self.handle_mouse(mouse)),
            _ => Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod floor_guard {
    use crate::guard_support::{code_only, production_half, test_module_files};
    use crate::size_guard::{is_test_module, rust_sources};
    use std::path::Path;

    /// The functions that may ask whether the frame fits: input dispatch, the
    /// resize that leaves panes their size, and the frame that draws the
    /// notice. Key, mouse and Lua handling never ask (#1874): the floor is one
    /// rule in one place.
    const ALLOWED: &[(&str, &str)] = &[
        ("src/app/key_dispatch/below_floor.rs", "handle_input"),
        ("src/app/key_dispatch/mod.rs", "handle_resize"),
        ("src/app/render/layout.rs", "frame_too_small"),
        ("src/app/render/mod.rs", "render_once"),
    ];

    /// The name of the function the byte at `at` sits in.
    fn enclosing_fn(code: &str, at: usize) -> &str {
        let before = &code[..at];
        let start = before.rfind("fn ").map_or(0, |i| i + 3);
        before[start..]
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default()
    }

    #[test]
    #[ignore = "red: #1874 no floor yet"]
    fn the_floor_is_checked_only_where_input_is_dispatched() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sources = rust_sources(repo);
        let declared = test_module_files(&sources, is_test_module);
        let mut checks = Vec::new();
        for (path, src) in &sources {
            if is_test_module(path) || declared.contains(path) {
                continue;
            }
            let code = code_only(&production_half(src));
            for shape in ["frame_too_small(", "frame_fits("] {
                for (at, _) in code.match_indices(shape) {
                    // The definition, not a check.
                    if code[..at].ends_with("fn ") {
                        continue;
                    }
                    checks.push((path.clone(), enclosing_fn(&code, at).to_string()));
                }
            }
        }
        assert!(
            checks
                .iter()
                .any(|(p, f)| p == ALLOWED[0].0 && f == ALLOWED[0].1),
            "found no floor check in input dispatch: the guard checks nothing ({checks:?})"
        );
        let stray: Vec<_> = checks
            .iter()
            .filter(|(p, f)| !ALLOWED.iter().any(|(ap, af)| p == ap && f == af))
            .collect();
        assert!(
            stray.is_empty(),
            "the floor is checked outside input dispatch: {stray:?}. Key, mouse and Lua \
             handling take input already past App::handle_input"
        );
    }
}
