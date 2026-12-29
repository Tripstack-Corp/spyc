//! `[pane] jars` in a config of the user's own: it does nothing, and `false`
//! is said once, at the start (#1612).

use super::*;

/// What the start says of `jars = false`, as the status line begins it.
const SAID: &str = "[pane] jars = false does nothing";

/// A spyc whose config turns jars off runs its startup tab in a jar all the
/// same, and says that the line does nothing. One whose config turns them on
/// says nothing of it.
#[test]
fn a_config_that_turns_jars_off_is_told_and_its_tabs_run_in_jars() {
    for (jars, told) in [(false, true), (true, false)] {
        let dirs = dirs();
        std::fs::write(
            dirs.home.join(".spycrc.toml"),
            format!(
                "[pane]\njars = {jars}\ntabs = [\"sh -c 'echo $$ >> {}; exec cat'\"]\n",
                dirs.pidfile.display()
            ),
        )
        .unwrap();
        std::fs::write(dirs.project.join("listed-mark"), "").unwrap();
        let mut left = Leftovers(Vec::new());
        let spyc = Spyc::start(&dirs, &[]);
        left.0.push(spyc.pid());
        spyc.eventually("the project listed", || spyc.shows("listed-mark"));
        spyc.eventually("the tab's program runs", || {
            !noted(&dirs.pidfile).is_empty()
        });
        let program = noted(&dirs.pidfile)[0];
        left.0.push(program);
        let jars_there = sockets_under(&dirs.runtime.join("spyc").join("jars"));
        assert_eq!(
            jars_there.len(),
            1,
            "with jars = {jars}, the tab runs in no jar"
        );
        if told {
            spyc.eventually("spyc says that the line does nothing", || spyc.shows(SAID));
        } else {
            assert!(!spyc.shows(SAID), "jars = true was told of");
        }
        assert_eq!(noted(&dirs.pidfile), [program], "the program ran twice");
        spyc.crash();
    }
}
