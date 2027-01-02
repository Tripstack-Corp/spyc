//! What a master's `ssh` says on its standard error: why it ended, and the
//! address it is connected to. And what spyc says of a login that it gave up.
//!
//! A host and every jump host on the way write there too (a banner), so nothing
//! in it is taken for more than text but an address that parses as one.

use std::net::{IpAddr, Ipv4Addr};

use super::ssh::{MASTER_WAIT, OUTPUT_MAX};

/// Has `ssh` say where it is connected to ([`connected_to`]), whatever the user's
/// configuration has it say.
pub(super) const WITH_ITS_ADDRESS: [&str; 2] = ["-o", "LogLevel=VERBOSE"];

/// How `ssh` notes that it has logged in: `Authenticated to NAME ([ADDRESS]:PORT)
/// using "publickey".`, or `(via proxy)` in the address's place. It follows, on the
/// same line, a banner that ends with no line break.
const LOGGED_IN: &str = "Authenticated to ";

/// The address at the other end of the connection of an `ssh` that `said` this:
/// the one this machine connected to, as its own socket has it, not what the host
/// calls itself, which is another behind a NAT. `None` through a proxy or a jump
/// host, where that socket isn't the host's.
///
/// The last such note counts: a host's banner comes before it, and a jump host's
/// `ssh`, which may note its own login, has logged in by then.
pub(super) fn connected_to(said: &str) -> Option<IpAddr> {
    let (_, note) = said.rsplit_once(LOGGED_IN)?;
    let (_, at) = note.lines().next()?.split_once(" ([")?;
    parsed(at.split_once("]:")?.0)
}

/// `text` as an address, without the interface that a link-local one names
/// (`fe80::1%en0`).
pub(super) fn parsed(text: &str) -> Option<IpAddr> {
    let address = text.split('%').next()?;
    address.parse().ok().map(|at: IpAddr| at.to_canonical())
}

/// What an `ssh` that `said` this wrote of its connection after it had logged in: a
/// host's banner is before that, and is never why a connection went. Nor is what it says
/// of one channel or forward, while the connection goes on. Nothing where `said` is as
/// much as is read, as its end may be missing.
pub(super) fn after_login(said: &str) -> String {
    if u64::try_from(said.len()).is_ok_and(|len| len >= OUTPUT_MAX) {
        return String::new();
    }
    let note = said.rsplit_once(LOGGED_IN).map(|(_, note)| note);
    let after = note.and_then(|note| note.split_once('\n'));
    let lines = after.map_or("", |(_, after)| after).lines();
    let of_one = |line: &&str| line.starts_with("channel ") || line.starts_with("connect_to ");
    lines.filter(|l| !of_one(l)).collect::<Vec<_>>().join("\n")
}

/// How the other lines begin that `ssh` says only as [`WITH_ITS_ADDRESS`] has it:
/// what the connection carried, and the host's keys it has kept
/// (`UpdateHostKeys`), which come after the login and may name the address.
const NOTES: [&str; 5] = [
    "Transferred: ",
    "Bytes per second: ",
    "Learned new hostkey: ",
    "Deprecating obsolete hostkey: ",
    "Adding new key for ",
];

/// `line` up to a note of its connection that `ssh` makes as spyc asks it to.
fn before_a_note(line: &str) -> &str {
    // `FILE:LINE: Removed TYPE key for host HOST`.
    let removed = line.contains(": Removed ") && line.contains(" key for host ");
    if removed || NOTES.iter().any(|note| line.starts_with(note)) {
        return "";
    }
    line.split_once(LOGGED_IN).map_or(line, |(start, _)| start)
}

/// `line` with each address in it as `(address)`: a reason is flashed and kept in
/// the event log, where no host's address goes.
pub(super) fn without_addresses(line: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || matches!(c, ':' | '.' | '%' | '-' | '_');
    // `me@ADDRESS:`, `[ADDRESS]:22`, `ADDRESS:22,`.
    let clean = |word: &str| {
        let whole = [word, word.trim_end_matches([':', '.'])];
        let at = whole.into_iter().find(|at| parsed(at).is_some());
        let at = at.or_else(|| {
            let (at, _) = word.split_once(':')?;
            at.parse::<Ipv4Addr>().ok().map(|_| at)
        });
        at.map_or_else(
            || word.to_string(),
            |at| format!("(address){}", &word[at.len()..]),
        )
    };
    let mut cleaned = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find(part) {
        let (between, from) = rest.split_at(start);
        let (word, after) = from.split_at(from.find(|c| !part(c)).unwrap_or(from.len()));
        cleaned.push_str(between);
        cleaned.push_str(&clean(word));
        rest = after;
    }
    cleaned + rest
}

/// Whether an `ssh` through a master ended for this reason: the host gave it no session
/// (`MaxSessions`), so its command never ran.
pub(super) fn refused_a_session(why: &str) -> bool {
    why.contains("Session open refused by peer")
}

/// The line of `said`, all an `ssh` said, that tells why it ended, without the
/// address in it. It is the one that is shown, whether a connect failed, a
/// connection was lost or a step's own `ssh` ended.
///
/// Its last, but for a host reached through a jump host's `ssh` or a
/// `ProxyCommand`: that one says the reason, then spyc's `ssh` only that the
/// pipe to it closed, naming its end `UNKNOWN port`. A jump's that couldn't
/// reach the host says why, then `stdio forwarding failed`. The last line
/// before those is taken there, as before `Disconnected from`, which follows
/// a host's own reason for hanging up. A warning (`Warning: `, or `** ` as for a
/// weak key exchange) is taken only when there is nothing else, and what `ssh`
/// says of its workings (`debug1: `, with `LogLevel DEBUG` in the user's
/// configuration) only when there is no warning either.
///
/// A jump host's banner is taken for one when its `ssh` then gives none: ssh
/// prints a banner as it came, with nothing to mark it, so it reads as a
/// `ProxyCommand`'s own words do. What `ssh` notes of its connection
/// ([`WITH_ITS_ADDRESS`]) is no reason either, and holds an address.
pub(super) fn why_ended(said: &str) -> String {
    let lines = said.lines().rev().map(|l| before_a_note(l).trim());
    let lines = lines.filter(|l| !l.is_empty());
    // The last of the lines that tell the most.
    without_addresses(lines.min_by_key(|l| tells(l)).unwrap_or_default())
}

/// How much a line of an `ssh`'s tells of why it ended: the lower, the more.
fn tells(line: &str) -> u8 {
    const WORKINGS: [&str; 3] = ["debug1: ", "debug2: ", "debug3: "];
    const ONLY_CLOSED: [&str; 3] = [
        "kex_exchange_",
        "client_loop: send disconnect: ",
        "Disconnected from ",
    ];
    let begins = |starts: &[&str]| starts.iter().any(|with| line.starts_with(with));
    let warning = || {
        let word = line.split_at_checked("warning:".len());
        begins(&["** "]) || word.is_some_and(|(w, _)| w.eq_ignore_ascii_case("warning:"))
    };
    if begins(&WORKINGS) {
        3
    } else if warning() {
        2
    } else {
        let whole = line.contains("UNKNOWN port") || line == "stdio forwarding failed";
        u8::from(whole || begins(&ONLY_CLOSED))
    }
}

/// What is said of a login given up after [`MASTER_WAIT`], its `ssh` having
/// `said` that last: a login that waits for the user elsewhere, a check in a
/// browser, says where.
pub(super) fn gave_up(said: &str) -> String {
    let within = format!("{NO_ANSWER} {} s", MASTER_WAIT.as_secs());
    if said.is_empty() {
        within
    } else {
        format!("{within}; ssh last said: {said}")
    }
}

/// How [`gave_up`]'s words start.
const NO_ANSWER: &str = "no answer within";

/// [`gave_up`]'s words, if `said` is them, and what `ssh` said last, if anything.
pub fn gave_up_words(said: &str) -> Option<(&str, Option<&str>)> {
    let own = login_gave_up(said).then(|| said.split_once("; ssh last said: "))?;
    Some(own.map_or((said, None), |(own, ssh)| (own, Some(ssh))))
}

/// How a reason of [`super::Failure::CantConnect`] starts that is spyc's own, not
/// `ssh`'s words.
pub const SPYCS_WORDS: [&str; 4] = ["spyc ", "run ", "ssh ended and", "its tab closed"];

/// Whether `said` is [`gave_up`]'s.
pub(super) fn login_gave_up(said: &str) -> bool {
    said.starts_with(NO_ANSWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A login given up says what `ssh` said last, and nothing of it when it
    /// said nothing.
    #[test]
    fn a_login_given_up_ends_well_with_nothing_said() {
        assert_eq!(gave_up(""), "no answer within 60 s");
        assert_eq!(
            gave_up("visit https://login.example/a1b2"),
            "no answer within 60 s; ssh last said: visit https://login.example/a1b2"
        );
    }

    /// The address `ssh` says it is connected to, as OpenSSH 10.5 prints it, IPv4
    /// and IPv6, also after a banner with no line break; none through a proxy, and
    /// none that isn't an address.
    #[test]
    fn the_address_is_the_one_ssh_connected_to() {
        let at = |said: &str| connected_to(said).map(|at| at.to_string());
        let note = |at: &str| format!("Authenticated to box ({at}) using \"publickey\".\r\n");
        let told = |address: &str| at(&note(&format!("[{address}]:22")));
        assert_eq!(told("192.0.2.14").as_deref(), Some("192.0.2.14"));
        assert_eq!(told("2001:db8::1:7").as_deref(), Some("2001:db8::1:7"));
        assert_eq!(told("::ffff:192.0.2.14").as_deref(), Some("192.0.2.14"));
        assert_eq!(told("fe80::1%en0").as_deref(), Some("fe80::1"));
        assert_eq!(told("\u{1b}[31m192.0.2.14"), None);
        assert_eq!(told("box.example"), None);
        let forged = format!("Welcome {}hello ", note("[198.51.100.7]:22"));
        let real = format!("{forged}{}", note("[192.0.2.14]:22"));
        assert_eq!(at(&real).as_deref(), Some("192.0.2.14"));
        assert_eq!(at(&format!("{forged}{}", note("via proxy"))), None);
        assert_eq!(at(""), None);
    }

    /// A connection that went after its login has no banner for its reason.
    #[test]
    fn a_banner_is_never_why_a_connection_went() {
        let up = "Welcome\r\nAuthenticated to box ([192.0.2.14]:22) using \"publickey\".\r\n";
        let why = |said: &str| why_ended(&after_login(said));
        assert_eq!(why(up), "");
        let reason = "Timeout, server box not responding.";
        assert_eq!(why(&format!("{up}{reason}\r\n")), reason);
        assert_eq!(why("Welcome\r\n"), "", "no login");
        // Then ssh can't say goodbye either.
        let reset = "Read from remote host 192.0.2.14: Connection reset by peer";
        let goodbye = "client_loop: send disconnect: Broken pipe";
        assert_eq!(
            why(&format!("{up}{reset}\r\n{goodbye}\r\n")),
            reset.replace("192.0.2.14", "(address)")
        );
    }

    /// What a master says of one channel is no word on the connection, which went on
    /// for days after it; nor is anything when its last words can't be had.
    #[test]
    fn a_word_on_a_channel_is_never_why_a_connection_went() {
        let up = "Authenticated to box ([192.0.2.14]:22) using \"publickey\".\r\n";
        let old = "channel 3: open failed: connect failed: open failed\r\n\
                   connect_to /run/user/1/spyc/door: failed.\r\n";
        let why = |said: &str| why_ended(&after_login(said));
        assert_eq!(why(&format!("{up}{old}")), "");
        let reason = "Timeout, server box not responding.";
        assert_eq!(why(&format!("{up}{reason}\r\n{old}")), reason);
        let most = usize::try_from(super::super::ssh::OUTPUT_MAX).unwrap();
        let long = format!("{up}{}", "an old word\r\n".repeat(most / 13 + 1));
        assert_eq!(why(&long[..most]), "", "its end wasn't read");
    }

    /// What `ssh` notes of the connection is never why it ended, so no address
    /// gets into a failure that way.
    #[test]
    fn a_note_of_the_connection_is_never_the_reason() {
        let note = "Authenticated to box ([192.0.2.14]:22) using \"publickey\".\r\n";
        let sums = "Transferred: sent 3692, received 3632 bytes, in 0.0 seconds\r\n\
                    Bytes per second: sent 100032.5, received 98406.8\r\n";
        assert_eq!(why_ended(&format!("{note}{sums}")), "");
        assert_eq!(why_ended(&format!("hello {note}{sums}")), "hello");
        let reason = "Timeout, server box not responding.";
        assert_eq!(why_ended(&format!("{note}{reason}\r\n{sums}")), reason);
    }

    /// Nor is what it notes of the host's keys as it keeps them, as OpenSSH 10.5
    /// prints it, which names the address and a file here.
    #[test]
    fn a_note_of_the_hosts_keys_is_never_the_reason() {
        let note = "Authenticated to box ([192.0.2.14]:22) using \"publickey\".\r\n";
        let keys = "Learned new hostkey: ECDSA SHA256:Xr7h\r\n\
                    Deprecating obsolete hostkey: RSA SHA256:US5k\r\n\
                    Adding new key for [192.0.2.14]:22 to /home/me/.ssh/known_hosts: \
                    ecdsa-sha2-nistp256 SHA256:Xr7h\r\n\
                    /home/me/.ssh/known_hosts:3: Removed RSA key for host [192.0.2.14]:22\r\n";
        assert_eq!(why_ended(&format!("{note}{keys}")), "");
        let reason = "Timeout, server box not responding.";
        assert_eq!(why_ended(&format!("{note}{reason}\r\n{keys}")), reason);
    }

    /// A reason is flashed and kept in the event log, so an address in `ssh`'s own
    /// words is left out of it. A name, a port, a time or a version is not one.
    #[test]
    fn a_reason_holds_no_address() {
        for (said, reason) in [
            (
                "ssh: connect to host 192.0.2.14 port 22: Connection refused",
                "ssh: connect to host (address) port 22: Connection refused",
            ),
            (
                "Received disconnect from 2001:db8::1:7 port 22:2: Too many failures",
                "Received disconnect from (address) port 22:2: Too many failures",
            ),
            (
                "me@192.0.2.14: Permission denied (publickey).",
                "me@(address): Permission denied (publickey).",
            ),
            (
                "No ED25519 host key is known for [192.0.2.14]:2222 and you asked.",
                "No ED25519 host key is known for [(address)]:2222 and you asked.",
            ),
            (
                "Timeout, server fe80::1%en0 not responding.",
                "Timeout, server (address) not responding.",
            ),
            (
                "socat: connect(5, AF=2 192.0.2.14:22, 16): \"192.0.2.14\"\trefused",
                "socat: connect(5, AF=2 (address):22, 16): \"(address)\"\trefused",
            ),
            (
                "std::bad at ::1:, cafe::",
                "std::bad at (address):, (address)",
            ),
            (
                "box.example: OpenSSH_10.5 at 12:30:07, port 22: refused",
                "box.example: OpenSSH_10.5 at 12:30:07, port 22: refused",
            ),
        ] {
            assert_eq!(why_ended(&format!("{said}\r\n")), reason);
        }
    }

    /// What `ssh` says of its own workings (`LogLevel DEBUG` in the user's
    /// configuration) is no reason, wherever it stands, nor is a warning: each is
    /// given only where nothing else was said, a warning first.
    #[test]
    fn a_debug_line_is_the_reason_only_where_nothing_else_is_said() {
        let debug = "debug1: Connecting to box [192.0.2.14] port 22.\r\n\
                     debug2: fd 3 setting O_NONBLOCK\r\ndebug3: send packet\r\n";
        let reason = "Connection reset by peer";
        for said in [
            format!("{debug}{reason}\r\n"),
            format!("{reason}\r\n{debug}"),
        ] {
            assert_eq!(why_ended(&said), reason);
        }
        let closed = "Connection closed by UNKNOWN port 65535";
        assert_eq!(why_ended(&format!("{closed}\r\n{debug}")), closed);
        let warning = "Warning: Permanently added 'box' to the list of known hosts.";
        assert_eq!(why_ended(&format!("{warning}\r\n{debug}")), warning);
        let last = "debug1: Connecting to box [192.0.2.14] port 22.\r\n";
        assert_eq!(
            why_ended(last),
            last.trim().replace("192.0.2.14", "(address)")
        );
    }
}
