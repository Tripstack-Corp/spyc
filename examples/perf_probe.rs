//! Times spyc's hot paths, for the before and after table of a performance
//! change (`docs/drafts/PERFORMANCE_3_1_PLAN.md`):
//!
//! ```sh
//! cargo run --release --example perf_probe [NAME…]
//! ```
//!
//! Each NAME runs the scenarios whose name holds it, and none runs them all.
//! It prints and judges nothing: no time here passes or fails.
//!
//! spyc's home and state are the environment's, so it refuses to run unless
//! `SPYC_PERF_HOME` names a folder for them and `HOME`, `XDG_STATE_HOME`,
//! `XDG_CONFIG_HOME` and `XDG_RUNTIME_DIR` are in it: never the user's own.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, ensure};

fn bench(name: &str, iters: usize, mut f: impl FnMut()) {
    let mut samples_us = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples_us.push(t0.elapsed().as_nanos() as f64 / 1_000.0);
    }
    samples_us.sort_by(f64::total_cmp);
    let p50 = samples_us[iters / 2];
    let p95 = samples_us[(iters * 95) / 100];
    let p99 = samples_us[(iters * 99) / 100];
    println!("{name:<36} p50={p50:10.2}us  p95={p95:10.2}us  p99={p99:10.2}us");
}

/// The folder everything spyc writes goes to, checked to be apart from the
/// user's.
fn own_home() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("SPYC_PERF_HOME").context("SPYC_PERF_HOME names no folder")?;
    let home = std::fs::canonicalize(home).context("SPYC_PERF_HOME")?;
    for var in [
        "HOME",
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
    ] {
        let dir = std::env::var_os(var).with_context(|| format!("{var} is not set"))?;
        let dir = std::fs::canonicalize(dir).with_context(|| var.to_owned())?;
        ensure!(dir.starts_with(&home), "{var} is outside SPYC_PERF_HOME");
    }
    Ok(home)
}

fn fresh(dir: &Path) -> anyhow::Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(std::fs::create_dir_all(dir)?)
}

fn main() -> anyhow::Result<()> {
    let home = own_home()?;
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    for scenario in spyc::perf::scenarios() {
        if !wanted.is_empty() && !wanted.iter().any(|w| scenario.name.contains(w.as_str())) {
            continue;
        }
        let dir = home.join("work").join(scenario.name);
        fresh(&dir)?;
        for (name, text) in (scenario.files)() {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().context("a file has a folder")?)?;
            std::fs::write(path, text)?;
        }
        let step = (scenario.build)(&dir);
        bench(scenario.name, scenario.iters, step);
    }
    Ok(())
}
