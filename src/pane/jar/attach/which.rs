//! Which session `spyc attach` takes when none is named, of those in a jar of
//! their own and those never detached, and the question that picks one, which
//! `spyc shutdown` asks too. With no `-d` one that needs none comes first:
//! detached, or its terminal gone. With `-d` each is offered, since who types it
//! may mean any of them.

use std::io::{BufRead, IsTerminal as _, Write};

use anyhow::Context;

use super::plain::{self, At};
use super::takeover::{self, Seen};
use super::{Running, way_on};
use crate::state::sessions::{Manifest, format_relative_time, load_manifests, project_list_label};

/// The most columns of a session's folders in the question.
const FOLDERS_COLS: usize = 60;

/// A session there is.
enum Session<'a> {
    /// In a jar of its own, and who was seen to have it.
    Jarred(&'a Running, Seen),
    /// Never detached.
    Plain(Box<Manifest>, At),
}

impl Session<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Jarred(running, _) => &running.name,
            Self::Plain(saved, _) => &saved.name,
        }
    }

    fn is_free(&self) -> bool {
        match self {
            Self::Jarred(_, seen) => *seen == Seen::Free,
            Self::Plain(_, at) => *at == At::NoTerminal,
        }
    }

    /// Whether a live terminal was seen to have it, and `-d` can take it from
    /// there.
    fn is_open(&self) -> bool {
        match self {
            Self::Jarred(_, seen) => *seen == Seen::Attached,
            Self::Plain(saved, at) => {
                *at == At::ATerminal && saved.pid.is_some_and(crate::mcp::can_be_asked)
            }
        }
    }
}

/// The session to attach to.
pub(super) struct Found {
    pub(super) session: Running,
    /// What is said of the others, when any is open in another terminal.
    pub(super) elsewhere: Option<String>,
}

/// The session to attach to, of those `running` and those never detached: the
/// one there is, or the one the user picks. `None` when there is none this may
/// take.
pub(super) fn taken(running: &[Running], detach: bool) -> anyhow::Result<Option<Found>> {
    let jarred = running.iter().map(|r| (r, takeover::seen(&r.socket)));
    let mut sessions: Vec<Session> = jarred.map(|(r, seen)| Session::Jarred(r, seen)).collect();
    // With no terminal to take one to, what `spyc -r` does for it is said.
    if std::io::stdin().is_terminal() {
        sessions.extend(never_detached(running, plain::placed(None)));
    }
    let open = if detach { Vec::new() } else { open(&sessions) };
    if !detach && sessions.iter().any(Session::is_free) {
        sessions.retain(Session::is_free);
    } else if !detach && sessions.len() > 1 {
        let names: Vec<String> = (sessions.iter())
            .map(|s| spyc_jar::clean::shown_name(s.name()))
            .collect();
        anyhow::bail!(way_on::all_attached(&names));
    }
    let picked = match sessions.len() {
        0 => return Ok(None),
        1 => 0,
        _ => ask_which(
            &rows(&sessions, &load_manifests()),
            "Attach to which? ",
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )?,
    };
    let session = match sessions.swap_remove(picked) {
        // One attached elsewhere is refused with no `-d` before it is attached to.
        Session::Jarred(running, _) => running.clone(),
        Session::Plain(_, At::ATerminal) if !detach => return Ok(None),
        Session::Plain(saved, at) => plain::taken_from(&saved, at)?,
    };
    let elsewhere = way_on::open_elsewhere(&others(open, &session));
    Ok(Some(Found { session, elsewhere }))
}

/// The names of the `sessions` open in a terminal, in order, each once.
fn open(sessions: &[Session]) -> Vec<String> {
    let open = sessions.iter().filter(|s| s.is_open());
    let mut names: Vec<String> = open.map(|s| s.name().to_owned()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The names `open`, as shown, but any that means `session` too, which `-d`
/// might take for it.
fn others(open: Vec<String>, session: &Running) -> Vec<String> {
    open.into_iter()
        .filter(|name| !super::answers_to(session, name))
        .map(|name| spyc_jar::clean::shown_name(&name))
        .collect()
}

/// The sessions `placed` that aren't among those `running`. One just detached is
/// in both: its tabs' jars run with no owner until its new spyc has taken them.
fn never_detached(
    running: &[Running],
    placed: Vec<(Manifest, At)>,
) -> impl Iterator<Item = Session<'_>> {
    let runs = |name: &str| (running.iter()).any(|r| super::goes_by(&r.name, &r.address, name));
    (placed.into_iter())
        .filter(move |(saved, _)| !runs(&saved.name))
        .map(|(saved, at)| Session::Plain(Box::new(saved), at))
}

/// A line of the question.
struct Row {
    name: String,
    /// The name it started as.
    address: String,
    elsewhere: bool,
    /// Its age and folders, when another goes by its name.
    whereabouts: Option<String>,
}

/// A line for each of `sessions`, `saved` telling two of one name apart.
fn rows(sessions: &[Session], saved: &[Manifest]) -> Vec<Row> {
    let row = |session: &Session| {
        let name = session.name();
        let of_its_name = sessions.iter().filter(|s| s.name() == name).count();
        let (address, record) = match session {
            Session::Jarred(running, _) => {
                let record = saved.iter().find(|m| m.name == name && m.running());
                (running.address.clone(), record)
            }
            Session::Plain(saved, _) => (saved.name.clone(), Some(saved.as_ref())),
        };
        Row {
            name: name.to_owned(),
            address,
            elsewhere: !session.is_free(),
            whereabouts: record.filter(|_| of_its_name > 1).map(whereabouts),
        }
    };
    sessions.iter().map(row).collect()
}

/// When `session` was saved and the folders of its projects, as `spyc -r` lists
/// them.
fn whereabouts(session: &Manifest) -> String {
    let folders = match session.projects.as_slice() {
        [one] => spyc_jar::clean::shown_path(&one.anchor().display().to_string(), FOLDERS_COLS),
        several => spyc_jar::clean::shown(&project_list_label(several), FOLDERS_COLS),
    };
    format!("{}  {folders}", format_relative_time(session.epoch_secs))
}

/// List `running` on `output`, ask `question`, and read which one from
/// `input`: its number or its name.
pub fn ask<'a>(
    running: &'a [Running],
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<&'a Running> {
    let row = |r: &Running| Row {
        name: r.name.clone(),
        address: r.address.clone(),
        elsewhere: r.client.is_some(),
        whereabouts: None,
    };
    let rows: Vec<Row> = running.iter().map(row).collect();
    Ok(&running[ask_which(&rows, question, input, output)?])
}

/// [`ask`], of `rows`: the picked one's place.
fn ask_which(
    rows: &[Row],
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<usize> {
    for (i, row) in rows.iter().enumerate() {
        let name = spyc_jar::clean::shown_name(&row.name);
        let was = if row.name == row.address {
            String::new()
        } else {
            format!(" ({})", spyc_jar::clean::shown_name(&row.address))
        };
        let attached = if row.elsewhere {
            "  (attached elsewhere)"
        } else {
            ""
        };
        let whereabouts = (row.whereabouts.as_ref()).map_or_else(String::new, |w| format!("  {w}"));
        writeln!(output, "{:>3}  {name}{was}{attached}{whereabouts}", i + 1)?;
    }
    write!(output, "{question}")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    let answer = line.trim();
    let numbered = answer.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    if let Some(i) = numbered.filter(|i| *i < rows.len()) {
        return Ok(i);
    }
    let named = |row: &Row| super::goes_by(&row.name, &row.address, answer);
    let mut named = (0..rows.len()).filter(|i| named(&rows[*i]));
    let one = named
        .next()
        .with_context(|| format!("{answer:?} is none of them"))?;
    anyhow::ensure!(
        named.next().is_none(),
        "{answer:?} is the name of more than one: answer with its number"
    );
    Ok(one)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: u64, name: &str, dir: &str) -> Box<Manifest> {
        let at = crate::sysinfo::epoch_secs() - 300 * id;
        Box::new(Manifest::one_project(id, at, name, dir, Vec::new()))
    }

    /// Two sessions of one name are told apart by their folders and ages, and
    /// taken by their numbers; one alone in its name shows neither.
    #[test]
    fn two_sessions_of_one_name_show_their_folders_and_ages() {
        let sessions = [
            Session::Plain(saved(1, "ANISE", "/w/one"), At::NoTerminal),
            Session::Plain(saved(2, "ANISE", "/w/two"), At::ATerminal),
            Session::Plain(saved(3, "CLOVE", "/w/three"), At::NoTerminal),
        ];
        let rows = rows(&sessions, &[]);
        let mut shown = Vec::new();
        let picked = ask_which(&rows, "?", &mut &b"2\n"[..], &mut shown).unwrap();
        assert_eq!(picked, 1);
        assert_eq!(
            String::from_utf8(shown).unwrap(),
            "  1  ANISE  5 minutes ago  /w/one\n  \
             2  ANISE  (attached elsewhere)  10 minutes ago  /w/two\n  \
             3  CLOVE\n?"
        );
        let answer = |line: &[u8]| ask_which(&rows, "?", &mut &line[..], &mut Vec::new());
        assert_eq!(answer(b"clove\n").unwrap(), 2);
        let why = answer(b"ANISE\n").unwrap_err().to_string();
        assert!(why.contains("its number"), "{why}");
        assert!(answer(b"4\n").is_err() && answer(b"\n").is_err());
    }

    /// Of the others, one a terminal is seen to have is named, once. One nobody
    /// can say of isn't, nor one whose spyc can't be asked for it, nor one of the
    /// taken session's own name.
    #[test]
    fn only_a_session_seen_open_elsewhere_is_named() {
        let jarred = |name: &str| Running {
            name: name.into(),
            address: name.into(),
            socket: "/s/x.sock".into(),
            client: None,
        };
        let [taken, sage, clove, mace] = ["ANISE", "SAGE", "CLOVE", "MACE"].map(jarred);
        let sessions = [
            Session::Jarred(&taken, Seen::Free),
            Session::Jarred(&taken, Seen::Attached),
            Session::Jarred(&sage, Seen::Attached),
            Session::Jarred(&sage, Seen::Attached),
            Session::Jarred(&clove, Seen::Attached),
            Session::Jarred(&mace, Seen::CantTell),
            Session::Plain(saved(1, "CUMIN", "/w"), At::ATerminal),
            Session::Plain(saved(2, "BASIL", "/w"), At::NoTerminal),
        ];
        let named = others(open(&sessions), &taken);
        assert_eq!(named, ["CLOVE", "SAGE"]);
        let said = way_on::open_elsewhere(&named).unwrap();
        assert_eq!(
            said,
            "CLOVE and SAGE are open in other terminals: `spyc attach -d NAME` takes one"
        );
        assert_eq!(
            way_on::open_elsewhere(&named[..1]).unwrap(),
            "CLOVE is open in another terminal: `spyc attach -d CLOVE` takes it"
        );
        let three = ["A", "B", "C"].map(String::from);
        let said = way_on::open_elsewhere(&three).unwrap();
        assert!(said.starts_with("A, B and C are open"), "{said}");
        assert_eq!(way_on::open_elsewhere(&[]), None);
    }

    /// A session that has just gone to a jar of its own, its tabs' jars not yet
    /// taken by its new spyc, is offered once, by the name it goes by or started
    /// as.
    #[test]
    fn a_session_just_detached_is_offered_once() {
        let running = [Running {
            name: "CLOVE".into(),
            address: "ANISE".into(),
            socket: "/s/ANISE.sock".into(),
            client: None,
        }];
        let at = |id, name| (*saved(id, name, "/w"), At::NoTerminal);
        let placed = vec![at(1, "CLOVE"), at(2, "ANISE"), at(3, "SAGE")];
        let left: Vec<_> = (never_detached(&running, placed))
            .map(|s| s.name().to_owned())
            .collect();
        assert_eq!(left, ["SAGE"]);
    }

    /// A name and a folder off disk can't draw on the terminal that asks.
    #[test]
    fn what_the_question_shows_is_cleaned() {
        let odd = |id| saved(id, "AN\u{1b}[2JISE", "/w/\u{1b}[2J");
        let sessions = [1, 2].map(|id| Session::Plain(odd(id), At::NoTerminal));
        let mut shown = Vec::new();
        ask_which(&rows(&sessions, &[]), "?", &mut &b"1\n"[..], &mut shown).unwrap();
        assert!(!shown.contains(&0x1b), "{shown:?}");
    }
}
