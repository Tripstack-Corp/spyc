//! A start its host refuses (#2182): nothing of the tab ever ran, and the tab
//! says no more than that, in the user's words.

use super::*;

/// No build for the host.
fn no_build(target: Target) -> Result<Sources, Failure> {
    Err(Failure::NotCarried {
        target,
        looked: PathBuf::from("/nowhere"),
    })
}

/// A new tab that was refused, tried again and refused again, never says that
/// its program may still run.
#[test]
fn a_refused_starts_program_isnt_said_to_run() {
    let Some(scene) = Scene::new("rt-refused") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        crate::remote::ssh::hosts().note_way(
            scene.name,
            Way {
                sources: Arc::new(no_build),
                ..scene.way(None, &[])
            },
        );
        app.dispatch_command(&format!("tab @rt-refused {}", scene.noting()));
        for again in [false, true] {
            if again {
                assert!(!restart(&mut app), "asked about a program that never ran");
            }
            land(&mut app);
            eventually("the tab to say why", || {
                shown(&mut app).contains("^a R tries again")
            });
            let said = shown(&mut app);
            assert!(!said.contains("may still run"), "again {again}: {said}");
            assert!(!tabs(&mut app).active().detached(), "again {again}: {said}");
        }
        assert_eq!(scene.starts(), []);
    });
}

/// A host whose runtime directory's path is too long for a socket: the tab
/// names the variable that says where it is, not the system call's limit.
#[test]
fn a_hosts_too_long_directory_is_said_plainly() {
    let Some(mut scene) = Scene::new("rt-long") else {
        return;
    };
    let long = scene.dir.path().join("x".repeat(100));
    std::fs::create_dir(&long).expect("a long directory");
    let set = [("XDG_RUNTIME_DIR", long.to_str().expect("its path"))];
    scene.ssh = SshHost::start_far_env(&set).expect("a host, as before");
    scene.run(|scene| {
        let mut app = scene.app();
        app.dispatch_command(&format!("tab @rt-long {}", scene.noting()));
        land(&mut app);
        eventually("the tab to say why", || {
            shown(&mut app).contains("^a R tries again")
        });
        // A long path breaks the words after it at the tab's edge.
        let said = shown(&mut app).replace(' ', "");
        for word in ["rt-long", "toolong", "XDG_RUNTIME_DIR", "TMPDIR"] {
            assert!(said.contains(word), "no {word}: {said}");
        }
        assert!(!said.contains("SUN_LEN"), "{said}");
        assert_eq!(scene.starts(), []);
    });
}
