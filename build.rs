//! Build script: embed git SHA and build timestamp into the binary.

use std::process::Command;

fn main() {
    let sha = run_trimmed(Command::new("git").args(["rev-parse", "--short", "HEAD"]));
    println!("cargo:rustc-env=SPYC_GIT_SHA={sha}");

    let ts = run_trimmed(Command::new("date").args(["-u", "+%Y-%m-%d %H:%M:%S UTC"]));
    println!("cargo:rustc-env=SPYC_BUILD_TIME={ts}");

    let rustc = run_trimmed(Command::new("rustc").arg("--version"));
    println!("cargo:rustc-env=SPYC_RUSTC_VERSION={rustc}");

    embed_licences();

    // Re-run when HEAD moves. `.git/HEAD` only changes on checkout (its
    // content is `ref: refs/heads/<branch>`, stable across commits), and a
    // `rerun-if-changed` on the `.git/refs/heads/` *directory* is shallow —
    // it misses both in-place edits to a ref file and refs nested under a
    // `feat/...` subdir. `.git/logs/HEAD` (the reflog) gets a fresh line on
    // every commit/checkout/reset/merge, so it reliably catches new commits
    // on the current branch.
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/logs/HEAD");
}

/// What `spyc --licenses` prints (`src/licences.rs`): the gzip `SPYC_LICENCES`
/// names, which `make licences` writes, or nothing when it isn't set.
fn embed_licences() {
    println!("cargo:rerun-if-env-changed=SPYC_LICENCES");
    let packed = std::env::var_os("SPYC_LICENCES").map_or_else(Vec::new, |from| {
        let from = std::path::PathBuf::from(from);
        println!("cargo:rerun-if-changed={}", from.display());
        std::fs::read(&from).unwrap_or_else(|e| panic!("SPYC_LICENCES, {}: {e}", from.display()))
    });
    let out = std::env::var_os("OUT_DIR").expect("cargo names OUT_DIR");
    std::fs::write(std::path::Path::new(&out).join("licences.gz"), packed)
        .expect("write licences.gz to OUT_DIR");
}

fn run_trimmed(cmd: &mut Command) -> String {
    cmd.output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map_or_else(|| "unknown".to_string(), |s| s.trim().to_string())
}
