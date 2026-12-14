//! A restart's hold on its tab's own connection to the jar (#1792): what
//! the jar sends after the tab's pane has gone still comes over it, so the
//! restart sees the program's exit, never a lost connection, and never
//! starts a program before the old one's end has come.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::time::Duration;

    use spyc_jar::proto::Msg;

    use super::super::ReplayGate;
    use super::super::tests::host_in_fake_jar_gated;

    /// Once the restart holds the connection, the tab's pane goes; the
    /// program's output after that is read and dropped, and the exit that
    /// follows it comes to the restart as the program's, not as a lost jar.
    #[test]
    fn a_handed_connection_reads_past_the_gone_pane_to_the_programs_exit() {
        let (mut jar, host) = host_in_fake_jar_gated(4242, ReplayGate::open());
        let mut own = host
            .own_link()
            .expect("premise: the tab's connection stands");
        own.hand_over();
        drop(host);
        // More than the pane's queue holds: each finds the pane gone.
        for n in 0..200u64 {
            jar.send(&Msg::Output {
                offset: n * 6,
                bytes: b"output".to_vec(),
            });
        }
        jar.send(&Msg::Exited {
            code: 9,
            signaled: true,
        });
        crate::patience::until(
            "the restart to hear how its program ended",
            Duration::from_millis(10),
            || own.exit().is_some(),
        );
        assert_eq!(
            own.exit().and_then(|e| e.signal().map(str::to_string)),
            Some("signal 9".to_string()),
            "the connection read as lost once the pane went"
        );
    }
}
