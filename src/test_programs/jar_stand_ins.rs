//! The stand-ins a test starts a jar through: each runs the real `spyc-jar`,
//! held, slow, outliving its end or numbering its starts.

use std::path::Path;

use super::{CAP_JOB, looks, waits_for};

/// A `spyc-jar` that touches `began` (when given) and runs `jar` once `go`
/// exists, giving up once `go`'s directory or the test process has gone.
pub fn gated_jar(began: Option<&Path>, go: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n{began}{CAP_JOB}\n{waits}\nexec '{jar}' \"$@\"\n",
        began = began.map_or_default(|b| format!(": > '{}'\n", b.display())),
        waits = waits_for(go),
        jar = jar.display(),
    )
}

/// A `spyc-jar` that runs `jar` once `gate` has gone, stopping before a signal
/// once the FIFO for it is beside `gate` (`SPYC_JAR_PAUSE`).
pub fn jar_held_by(gate: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n{CAP_JOB}\nwhile [ -e '{gate}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.01; done\nkill $! 2>/dev/null\nSPYC_JAR_PAUSE=signal-looked SPYC_JAR_PAUSE_DIR='{dir}' exec '{jar}' \"$@\"\n",
        gate = gate.display(),
        dir = gate.parent().expect("a directory").display(),
        test = std::process::id(),
        jar = jar.display(),
    )
}

/// A `spyc-jar` whose process outlives the jar it runs, as a killed jar's
/// process can outlive its connections and its lock: it runs `jar` as its
/// child, then stays until `told` exists and two seconds more, or until
/// `told`'s directory or the test process has gone, or its cap.
pub fn jar_outliving_its_end(told: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n'{jar}' \"$@\"\nn=0; while [ $n -lt {looks} ] && [ -d '{dir}' ] && kill -0 {test} 2>/dev/null && [ ! -e '{told}' ]; do n=$((n+1)); sleep 0.05; done\nn=0; while [ $n -lt 40 ] && [ -d '{dir}' ] && kill -0 {test} 2>/dev/null; do n=$((n+1)); sleep 0.05; done\n",
        jar = jar.display(),
        looks = looks(20),
        dir = told.parent().expect("a directory").display(),
        test = std::process::id(),
        told = told.display(),
    )
}

/// A `spyc-jar` that runs `jar` for anything but a start (`--wire`); a
/// start notes its pid in `waiting`, which appears with the pid in it, and
/// waits for `go`, giving up once `root` or the test process has gone.
pub fn jar_starting_on_go(waiting: &Path, go: &Path, root: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\n{CAP_JOB}\necho $$ > '{waiting}.new' && mv '{waiting}.new' '{waiting}' || exit 1\nwhile [ ! -e '{go}' ]; do [ -d '{root}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        waiting = waiting.display(),
        go = go.display(),
        root = root.display(),
        test = std::process::id(),
    )
}

/// A `spyc-jar` that runs `jar` for anything but a start (`--wire`); each
/// start adds its pid to `began` and waits for `go-N` beside it, N its
/// start's number from 1. `run` there runs `jar`; `orphan` starts
/// `program` in the background and holds the start, never answering. A
/// start gives up once `began`'s directory or the test process has gone.
pub fn jar_numbering_its_starts(began: &Path, program: &str, jar: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \" $* \" in *\" --wire \"*) ;; *) exec '{jar}' \"$@\";; esac\n{CAP_JOB}\necho $$ >> '{began}' || exit 1\nn=$(wc -l < '{began}' | tr -d ' ')\nwhile [ ! -e '{dir}/go-'$n ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\ncase $(cat '{dir}/go-'$n) in orphan) {program} & exec tail -f /dev/null;; esac\nkill $! 2>/dev/null\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        began = began.display(),
        dir = began.parent().expect("a directory").display(),
        test = std::process::id(),
    )
}

/// A `spyc-jar` that runs `jar`. A start (`--wire`) made while `told`
/// exists removes it and waits until the spyc that started it has saved its
/// session (a session file in `sessions` names a pid, or its debug log in
/// `logs` says its autosave was held), then stops that spyc, noting its pid
/// in `stopped`. It gives up once `logs` or the test process has gone.
pub fn jar_stopping_its_spyc_once_saved(
    told: &Path,
    sessions: &Path,
    logs: &Path,
    stopped: &Path,
    jar: &Path,
) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\nif [ -e '{told}' ]; then\n {CAP_JOB}\n rm -f '{told}'\n until grep -qsE '^  \"pid\": [0-9]' '{sessions}'/*.json || grep -qs 'autosave held' '{logs}'/spyc-debug-*.log; do\n  [ -d '{logs}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.1\n done\n echo $PPID > '{stopped}' || exit 1; kill -STOP $PPID\n kill $! 2>/dev/null\nfi\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        told = told.display(),
        stopped = stopped.display(),
        sessions = sessions.display(),
        logs = logs.display(),
        test = std::process::id(),
    )
}
