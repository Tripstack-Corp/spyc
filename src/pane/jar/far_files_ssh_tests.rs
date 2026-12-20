//! A remote agent tab's far files through real OpenSSH
//! (`tests/common/ssh_host.rs`): a push into the far xfer directory, a read
//! and the far homes through the master, and a far follower that ends with
//! its tab and goes stale, never empty, when its link dies. Each skips,
//! saying why, where OpenSSH can't run; on CI's Linux jobs it fails instead.

#[path = "../../../tests/common/ssh_host.rs"]
mod ssh_host;

use std::path::Path;
use std::process::Command;
use std::sync::mpsc;

use crate::pane::jar::remote::Link;
use super::*;
use crate::patience::HANG_GUARD;
use ssh_host::SshHost;

/// How the test looks again at the far side's processes.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(20);

fn link(host: &SshHost) -> Link {
    let client = host.client();
    Link {
        program: client.program,
        args: client.args,
        env: client.env,
        control: None,
        alias: client.host.to_string(),
    }
}

/// Whether a process names `marker` on its command line; the far side is
/// this machine.
fn runs(marker: &str) -> bool {
    Command::new("pgrep")
        .args(["-f", marker])
        .status()
        .unwrap()
        .success()
}

#[test]
fn an_image_pushed_through_the_master_lands_in_the_far_homes_xfer_directory() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let far = link(&host);
    let png = b"\x89PNG\r\n\x1a\nfar image".to_vec();
    let path = push(&far, "tab-7", "paste-1.png", &png)
        .unwrap_or_else(|e| panic!("the push: {e:#}\n{}", host.said()));
    assert_eq!(
        Path::new(&path),
        host.remote_dir().join(".cache/spyc/xfer/tab-7/paste-1.png")
    );
    assert_eq!(read(&far, &path, MAX_READ_BYTES).unwrap(), png);
    let homes = homes(&far).unwrap();
    assert_eq!(homes.home, host.remote_dir().display().to_string());
    assert_eq!(homes.claude, format!("{}/.claude", homes.home));
}

#[test]
fn a_far_follower_through_the_master_reads_what_its_file_gains_and_ends_with_its_tab() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let far = link(&host);
    let path = host.remote_dir().join("session-ssh-follow.jsonl");
    std::fs::write(&path, b"first\n").unwrap();
    let (lines, got) = mpsc::channel();
    let tail = FarTail::follow(
        &far,
        &path.display().to_string(),
        move |l| lines.send(l.to_vec()).unwrap(),
        || {},
    )
    .unwrap_or_else(|e| panic!("the follow: {e:#}\n{}", host.said()));
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"first\n");
    std::io::Write::write_all(
        &mut std::fs::File::options().append(true).open(&path).unwrap(),
        b"second\n",
    )
    .unwrap();
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"second\n");
    drop(tail);
    let marker = path.display().to_string();
    let mut patience = crate::patience::Patience::new("the far tail to end with its tab");
    while runs(&marker) {
        patience.tick(|| host.said());
        std::thread::sleep(LOOK_AGAIN);
    }
}

#[test]
fn a_far_follower_whose_link_dies_is_stale_and_leaves_no_far_tail() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let far = link(&host);
    let path = host.remote_dir().join("session-ssh-lost.jsonl");
    std::fs::write(&path, b"seen\n").unwrap();
    let (lines, got) = mpsc::channel();
    let (wakes, woken) = mpsc::channel();
    let tail = FarTail::follow(
        &far,
        &path.display().to_string(),
        move |l| lines.send(l.to_vec()).unwrap(),
        move || {
            let _ = wakes.send(());
        },
    )
    .unwrap_or_else(|e| panic!("the follow: {e:#}\n{}", host.said()));
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"seen\n");
    host.kill_link();
    let mut patience = crate::patience::Patience::new("the follower to hear its link go");
    while tail.state() == TailState::Following {
        let _ = woken.recv_timeout(LOOK_AGAIN);
        patience.tick(|| host.said());
    }
    assert!(
        matches!(tail.state(), TailState::Stale(_)),
        "{:?}",
        tail.state()
    );
    assert_eq!(tail.offset(), 5, "what it read is kept");
    let marker = path.display().to_string();
    let mut patience = crate::patience::Patience::new("the far tail to end with its link");
    while runs(&marker) {
        patience.tick(|| host.said());
        std::thread::sleep(LOOK_AGAIN);
    }
}
