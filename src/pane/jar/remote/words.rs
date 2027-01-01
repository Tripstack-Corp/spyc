//! What a tab says while it waits for its host (#2874), in short lines: what is
//! wrong, what `ssh`'s own words say of why, those words whole, what becomes of the
//! tab's program and what the user has to do, if anything.

use super::Failure;
use crate::remote;

/// This machine, as a user calls it.
pub const fn this_machine() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This computer"
    }
}

/// `host` can't be reached or used, as `e` says, from `machine`
/// ([`this_machine`]): what a tab says whose link `dropped` or that had none yet,
/// with a program that `may_run` there.
pub fn unreached(host: &str, e: &Failure, dropped: bool, may_run: bool, machine: &str) -> String {
    let clean = |said: &str| spyc_jar::clean::shown(said, spyc_jar::client::SHOWN_AT_MOST);
    let mut lines = Vec::new();
    match e {
        Failure::CantConnect(said) => {
            lines.push(if dropped {
                format!("The link to {host} dropped, and spyc can't reach it.")
            } else {
                format!("Can't reach {host}.")
            });
            lines.extend(if said.contains(HOST_KEY) {
                Some("ssh doesn't know its host key, or that key has changed.".into())
            } else if e.would_ask() {
                Some("ssh would ask you something, and spyc never asks.".into())
            } else {
                cause(said, machine)
            });
            lines.extend(whose_words(said).iter().map(|said| clean(said)));
        }
        Failure::Lost { step, said } => {
            lines.push(format!("The connection to {host} was lost while {step}."));
            lines.push(clean(said));
        }
        Failure::Ended { .. } => lines.push(format!("Trouble on {host}: {e}.")),
        _ => lines.push(format!("spyc can't use {host}: {e}.")),
    }
    lines.push(if may_run {
        "Your program there is left alone; it may still be running.".into()
    } else {
        "Your program starts there once spyc can reach it.".into()
    });
    if matches!(e, Failure::CantConnect(said) if said.contains(HOST_KEY)) {
        lines.push(format!(
            "Log in to {host} with ssh in a terminal: it says which. Then press ^a R."
        ));
    } else if e.would_ask() {
        lines.push(format!(
            "Log in to {host} with ssh in a terminal, or unlock your key. Then press ^a R."
        ));
    }
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}

/// `ssh`'s last words both for a key it never saw and for one that isn't the key it
/// knows: it would ask about the first, and refuses the second.
const HOST_KEY: &str = "Host key verification failed";

/// What `ssh`'s words are known to mean, and nothing more than they show.
fn cause(said: &str, machine: &str) -> Option<String> {
    const DOWN: &str = "Is the VPN or the network down?";
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    if has(&["Could not resolve hostname"]) {
        Some(format!("{machine} can't find its address. {DOWN}"))
    } else if has(&[
        "No route to host",
        "Network is unreachable",
        "Network is down",
    ]) {
        Some(format!("{machine} has no way to it. {DOWN}"))
    } else if has(&["timed out"]) {
        Some(format!("Nothing answered in time. {DOWN}"))
    } else if has(&["Connection refused"]) {
        Some("The connection was refused. ssh may not be running there.".into())
    } else {
        None
    }
}

/// Why a login failed, `ssh`'s words told from spyc's own.
fn whose_words(said: &str) -> Vec<String> {
    if let Some((spycs, sshs)) = remote::gave_up_words(said) {
        let sshs = sshs.map(|sshs| format!("ssh last said: {sshs}"));
        return std::iter::once(sentence(spycs)).chain(sshs).collect();
    }
    if remote::SPYCS_WORDS.iter().any(|own| said.starts_with(own)) {
        return vec![sentence(said)];
    }
    vec![format!(
        "ssh says: {}",
        said.strip_prefix("ssh: ").unwrap_or(said)
    )]
}

fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(said: &str, may_run: bool) -> Vec<String> {
        let e = Failure::CantConnect(said.into());
        let text = unreached("shop", &e, false, may_run, "This Mac");
        text.lines().map(ToString::to_string).collect()
    }

    /// Short lines, `ssh`'s words whole on one of their own.
    #[test]
    fn a_host_whose_address_isnt_found() {
        let said = "ssh: Could not resolve hostname shop.example.com: nodename nor servname \
                    provided, or not known";
        assert_eq!(
            says(said, true),
            [
                "Can't reach shop.",
                "This Mac can't find its address. Is the VPN or the network down?",
                "ssh says: Could not resolve hostname shop.example.com: nodename nor servname \
                 provided, or not known",
                "Your program there is left alone; it may still be running.",
            ]
        );
    }

    /// Each cause is one that `ssh`'s words show; for others only the words are given.
    #[test]
    fn a_cause_is_said_only_where_it_is_known() {
        for (said, cause) in [
            (
                "ssh: connect to host 192.0.2.7 port 22: Operation timed out",
                "Nothing answered in time. Is the VPN or the network down?",
            ),
            (
                "ssh: connect to host 192.0.2.7 port 22: Connection refused",
                "The connection was refused. ssh may not be running there.",
            ),
            (
                "ssh: connect to host 192.0.2.7 port 22: No route to host",
                "This Mac has no way to it. Is the VPN or the network down?",
            ),
            (
                "me@shop: Permission denied (publickey).",
                "ssh would ask you something, and spyc never asks.",
            ),
        ] {
            let lines = says(said, true);
            assert_eq!(lines[1], cause, "{said}");
            let words = said.strip_prefix("ssh: ").unwrap_or(said);
            assert_eq!(lines[2], format!("ssh says: {words}"));
        }
        let odd = says(
            "kex_exchange_identification: Connection reset by peer",
            true,
        );
        assert_eq!(
            odd[1],
            "ssh says: kex_exchange_identification: Connection reset by peer"
        );
        assert!(!odd.concat().contains("VPN"), "{odd:?}");
    }

    /// spyc's own words aren't said to be `ssh`'s.
    #[test]
    fn spycs_own_words_are_its_own() {
        for said in ["spyc is ending", "ssh ended and gave no reason"] {
            let lines = says(said, true).concat();
            assert!(!lines.contains("ssh says"), "{lines}");
        }
        let late = says(
            "no answer within 60 s; ssh last said: Connecting to shop",
            false,
        );
        assert_eq!(late[1], "No answer within 60 s.");
        assert_eq!(late[2], "ssh last said: Connecting to shop");
        assert_eq!(late[3], "Your program starts there once spyc can reach it.");
    }

    /// Where `ssh` would ask for something the user is told what to do.
    #[test]
    fn a_login_that_would_ask_says_what_to_do() {
        let asks = says("me@shop: Permission denied (publickey).", true);
        assert!(
            asks.last().unwrap().ends_with("Then press ^a R."),
            "{asks:?}"
        );
        let refused = says("Connection refused", true);
        assert!(!refused.concat().contains("^a R"), "{refused:?}");
    }

    /// `ssh` refuses a host whose key is another than the one it knows, and asks
    /// nothing; its last words are the same as for a key it never saw.
    #[test]
    fn a_host_key_that_ssh_doesnt_take_is_said_to_be_that() {
        let key = says("Host key verification failed.", true);
        assert_eq!(
            key[1],
            "ssh doesn't know its host key, or that key has changed."
        );
        assert_eq!(key[2], "ssh says: Host key verification failed.");
        let last = key.last().unwrap();
        assert!(last.contains("ssh in a terminal") && last.ends_with("Then press ^a R."));
        assert!(!key.concat().contains("unlock"), "{key:?}");
    }

    /// A control byte of another machine's reaches no tab.
    #[test]
    fn another_machines_words_are_cleaned() {
        let e = Failure::Lost {
            step: "asking what it is",
            said: "\u{1b}[2Jgone".into(),
        };
        let text = unreached("shop", &e, true, true, "This Mac");
        assert!(text.starts_with("The connection to shop was lost while asking what it is.\n"));
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }
}
