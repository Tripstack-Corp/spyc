//! #1863: a terminal that attaches and answers spyc's keyboard question, or
//! DA1, only once the probe has stopped waiting types nothing into spyc,
//! though the reply's `ESC` is read apart from the rest of it.

use super::*;

const DA1: &[u8] = b"\x1b[c";

/// What the terminal answers: every question on time but the keyboard's, and
/// DA1 once that was asked, which a terminal answers in order.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (
        b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
        b"\x1b_Gi=31;OK\x1b\\",
    ),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1bP+q524742\x1b\\", b"\x1bP0+r524742\x1b\\"),
    (b"\x1bP+q5463\x1b\\", b"\x1bP0+r5463\x1b\\"),
    (b"\x1bP$qm\x1b\\", b"\x1bP1$r0m\x1b\\"),
    (KEYBOARD_PROBE.as_bytes(), b"\x1b[?0u"),
    (DA1, b"\x1b[?62;22c"),
];

/// A terminal attached to a session's jar that holds the answers it is late
/// with.
struct Slow {
    tx: Sender,
    seen: Arc<Mutex<Vec<u8>>>,
    late: Arc<Mutex<Vec<&'static [u8]>>>,
}

impl Slow {
    fn attach(jar: &Jar) -> Self {
        let (client, welcome) = connect_jar(&jar.socket, Role::Owner, TOKEN);
        let Msg::Welcome { head, .. } = welcome else {
            panic!("expected a welcome, got {welcome:?}");
        };
        let (mut rx, tx) = client.split();
        tx.send(&Msg::Replay { from: head }).unwrap();
        tx.send(&Msg::Resize {
            rows: 30,
            cols: 100,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let late = Arc::new(Mutex::new(Vec::new()));
        {
            let (seen, late, tx) = (Arc::clone(&seen), Arc::clone(&late), tx.clone());
            std::thread::spawn(move || {
                let mut carry = Vec::new();
                while let Ok(msg) = rx.recv(READ_POLL) {
                    let Some(Msg::Output { offset, bytes }) = msg else {
                        continue;
                    };
                    for (query, answer) in asked_in(&mut carry, &bytes, ANSWERS) {
                        let keyboard = query == KEYBOARD_PROBE.as_bytes();
                        if keyboard || (query == DA1 && !late.lock().unwrap().is_empty()) {
                            late.lock().unwrap().push(answer);
                        } else {
                            let bytes = answer.to_vec();
                            let _ = tx.send(&Msg::Input { bytes });
                        }
                    }
                    seen.lock().unwrap().extend_from_slice(&bytes);
                    let _ = tx.send(&Msg::Ack {
                        offset: offset + bytes.len() as u64,
                    });
                }
            });
        }
        Self { tx, seen, late }
    }

    /// Whether spyc drew a frame after it asked about the keyboard: its
    /// probe had stopped waiting.
    fn drawn_since_asked(&self) -> bool {
        let text = String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned();
        text.rfind(KEYBOARD_PROBE)
            .is_some_and(|at| text[at..].contains("\x1b[?2026h"))
    }

    fn send(&self, bytes: &[u8]) {
        let bytes = bytes.to_vec();
        self.tx.send(&Msg::Input { bytes }).unwrap();
    }
}

/// Every key spyc's trace, under its state, has taken in.
pub fn traced_keys(dirs: &Dirs) -> Vec<String> {
    let mut look = vec![dirs.state.clone()];
    let mut keys = Vec::new();
    while let Some(dir) = look.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                look.push(entry.path());
            } else if name.starts_with("spyc-key-trace-") {
                let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                keys.extend(text.lines().filter(|l| l.contains("RX ")).map(String::from));
            }
        }
    }
    keys
}

#[test]
fn a_late_probe_reply_after_an_attach_types_nothing() {
    let dirs = Dirs::new();
    let jar = Jar::start_env(
        &dirs,
        session_socket(&dirs, NAME),
        &[("SPYC_KEY_TRACE", Path::new("1"))],
    );
    jar.wait_for_spyc();
    let terminal = Slow::attach(&jar);
    eventually("a frame once the probe stopped waiting", || {
        terminal.drawn_since_asked()
    });
    let late = terminal.late.lock().unwrap().clone();
    assert_eq!(late.len(), 2, "premise: the keyboard's answer and DA1's");
    for answer in late {
        // The pause only paces the terminal: spyc reads the `ESC` alone.
        for part in [&answer[..1], &answer[1..]] {
            terminal.send(part);
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    terminal.send(b"\x1b[B");
    let down = |keys: &[String]| keys.iter().any(|k| k.contains("code=Down"));
    eventually("spyc to take Down in", || down(&traced_keys(&dirs)));
    let keys = traced_keys(&dirs);
    assert_eq!(
        keys.len(),
        1,
        "a late reply was typed into spyc as keys: {keys:#?}"
    );
}
