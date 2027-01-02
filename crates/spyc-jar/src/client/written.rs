//! A client's writes to its jar, and the end of them: how far a write got as
//! its connection ended, which macOS and Linux say differently, and the
//! shutdown that ends one in hand.

use std::io;
use std::os::unix::net::UnixStream;

use crate::proto;

/// End `sock` both ways. macOS refuses that (`ENOTCONN`) once the peer has shut
/// its writing half, and leaves the writing half open here, a write blocked on
/// it blocked still: shut alone, it ends at once.
pub(super) fn shut(sock: &UnixStream) {
    if sock.shutdown(std::net::Shutdown::Both).is_err() {
        let _ = sock.shutdown(std::net::Shutdown::Write);
    }
}

/// Write `bytes`, frames of `lens` bytes each, and say how many went, fewer
/// once a write fails, and whether an `Input` frame among those that didn't
/// may have gone whole.
///
/// On Linux a write that fails has sent nothing. macOS fails one that the
/// connection's end cut off without saying how much of it went, only that its
/// last byte didn't. So there the bytes ahead of an `Input`'s last go in a
/// write of their own, which a failure shows never took the frame whole. Its
/// last byte goes with the frames behind it, so a client stopped just after
/// the frame has still sent the ping that asks for its answer (#2608).
pub(super) fn write_counted(mut sock: &UnixStream, bytes: &[u8], lens: &[usize]) -> (usize, bool) {
    use std::io::Write as _;
    let mut last_bytes = Vec::new();
    if cfg!(not(target_os = "linux")) {
        let mut start = 0;
        for len in lens {
            if proto::is_input(bytes[start + 4]) {
                last_bytes.push(start + len - 1);
            }
            start += len;
        }
    }
    let mut wrote = 0;
    while wrote < bytes.len() {
        let next = last_bytes.iter().find(|last| **last > wrote);
        let to = next.copied().unwrap_or(bytes.len());
        match sock.write(&bytes[wrote..to]) {
            Ok(n) if n > 0 => wrote += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => {
                let unsure = last_bytes
                    .iter()
                    .any(|last| wrote <= *last && last + 1 < to);
                return (wrote, unsure);
            }
        }
    }
    (wrote, false)
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    use super::{shut, write_counted};
    use crate::client::tests::pair;
    use crate::patience::{HANG_GUARD, until};
    use crate::proto::{self, Msg};

    /// Numbers that the same seed gives again.
    struct Seeded(u64);

    impl Seeded {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            usize::try_from((z ^ (z >> 31)) % n as u64).unwrap()
        }

        /// How much an `Input` carries: nothing, a key, about what macOS's
        /// socket holds (8 KiB), or far more.
        fn typed(&mut self) -> usize {
            match self.below(6) {
                0 => 0,
                1 => 1,
                2 => self.below(3000),
                3 | 4 => 8130 + self.below(70),
                _ => 8192 + self.below(300_000),
            }
        }
    }

    /// The jar's end of a connection that ends in an order of its own.
    struct JarsEnd {
        sock: Option<UnixStream>,
        read: Vec<u8>,
        /// It shut its reading half or closed, so what it hadn't read is lost.
        lost_some: bool,
    }

    impl JarsEnd {
        /// The jar's end, three times in four with a write already come.
        fn of(sock: UnixStream, seeded: &mut Seeded) -> Self {
            if seeded.below(4) > 0 {
                let readable = rustix::event::PollFlags::IN;
                assert!(crate::jar::ready(&sock, readable, HANG_GUARD));
            }
            Self {
                sock: Some(sock),
                read: Vec::new(),
                lost_some: false,
            }
        }

        /// One step of its end, or a read of what waits.
        fn step(&mut self, seeded: &mut Seeded) {
            use std::net::Shutdown;
            let Some(sock) = &mut self.sock else {
                return;
            };
            match seeded.below(8) {
                0..=2 => {
                    let mut some = vec![0; 1 + seeded.below(20_000)];
                    sock.set_nonblocking(true).unwrap();
                    if let Ok(n) = sock.read(&mut some) {
                        self.read.extend(&some[..n]);
                    }
                    sock.set_nonblocking(false).unwrap();
                }
                3 | 4 => {
                    let _ = sock.shutdown(Shutdown::Write);
                }
                5 => {
                    let _ = sock.shutdown(Shutdown::Both);
                    self.lost_some = true;
                }
                6 => {
                    self.sock = None;
                    self.lost_some = true;
                }
                _ => std::thread::yield_now(),
            }
        }

        /// Every byte it ever reads, the client's end shut.
        fn read_out(mut self) -> (Vec<u8>, bool) {
            if let Some(sock) = &mut self.sock {
                let mut some = vec![0; 1 << 16];
                loop {
                    let readable = rustix::event::PollFlags::IN;
                    let ends = crate::jar::ready(&*sock, readable, HANG_GUARD);
                    assert!(ends, "the client's writing half is open still");
                    // A reset ends it as an end of file does.
                    match sock.read(&mut some) {
                        Ok(n) if n > 0 => self.read.extend(&some[..n]),
                        _ => break,
                    }
                }
            }
            (self.read, self.lost_some)
        }
    }

    /// Whichever end shuts or closes first, and however much the jar reads,
    /// a write ends once this end is shut; an `Input` the jar read whole is
    /// never counted as surely not gone; and one is unsure only when all of
    /// it but its last byte went.
    #[test]
    fn an_input_the_jar_read_whole_is_never_said_not_to_have_gone() {
        let (mut cut, mut unsure_ones) = (0, 0);
        for seed in 0..3000 {
            let mut seeded = Seeded(seed);
            let frames: Vec<(bool, Vec<u8>)> = (0..=seeded.below(5))
                .map(|_| match seeded.below(4) {
                    0 => (false, proto::encode(&Msg::Ping { n: 1 })),
                    1 => {
                        let bytes = vec![b'r'; seeded.typed()];
                        (false, proto::encode(&Msg::Reply { bytes }))
                    }
                    _ => {
                        let bytes = vec![b'k'; seeded.typed()];
                        (true, proto::encode(&Msg::Input { bytes }))
                    }
                })
                .collect();
            let lens: Vec<usize> = frames.iter().map(|(_, frame)| frame.len()).collect();
            let bytes: Vec<u8> = frames.iter().flat_map(|(_, f)| f).copied().collect();
            let (ours, theirs) = UnixStream::pair().unwrap();
            if seeded.below(8) == 0 {
                // A jar that takes nothing for that long is given up on.
                let stall = Duration::from_millis(2);
                ours.set_write_timeout(Some(stall)).unwrap();
            }
            let given = (ours.try_clone().unwrap(), bytes.clone(), lens.clone());
            let writer = std::thread::spawn(move || write_counted(&given.0, &given.1, &given.2));
            let mut jar = JarsEnd::of(theirs, &mut seeded);
            for _ in 0..seeded.below(9) {
                jar.step(&mut seeded);
            }
            shut(&ours);
            until(
                &format!("the write of seed {seed} to end"),
                Duration::from_micros(50),
                || writer.is_finished(),
            );
            let (wrote, unsure) = writer.join().unwrap();
            let (read, lost_some) = jar.read_out();
            assert!(bytes.starts_with(&read), "seed {seed}: the order changed");
            assert!(
                lost_some || read.len() >= wrote,
                "seed {seed}: {wrote} bytes counted, and the jar read {}",
                read.len()
            );
            cut += usize::from(wrote < bytes.len());
            unsure_ones += usize::from(unsure);
            let mut end = 0;
            let mut all_but_one = false;
            for (is_input, frame) in &frames {
                end += frame.len();
                all_but_one |= *is_input && wrote + 1 == end;
                assert!(
                    !is_input || end <= wrote || unsure || read.len() < end,
                    "seed {seed}: the jar read an input whole that is said never to have gone"
                );
            }
            assert!(
                !unsure || all_but_one,
                "seed {seed}: unsure of an input, {wrote} bytes of {lens:?} gone"
            );
        }
        eprintln!("{cut} of 3000 writes were cut off, {unsure_ones} of them unsure");
        assert!(cut > 300, "premise: only {cut} writes were cut off");
    }

    /// The same of an outbox, whatever ends it and when, a `Close` queued
    /// ahead of the lease's end too: an input it says never went wasn't read
    /// whole.
    #[test]
    fn an_outbox_ended_in_any_order_never_sends_an_input_the_jar_read() {
        let (mut again, mut kept_back) = (0, 0);
        for seed in 0..3000 {
            let mut seeded = Seeded(!seed);
            let (client, theirs) = pair();
            let idle = Duration::from_secs(3600);
            let (_rx, out) = client.split_queued(idle, idle).unwrap();
            let ahead = seeded.below(3) == 0;
            if ahead {
                // Something of the tab's own fills the connection first.
                let bytes = vec![b'r'; seeded.typed()];
                out.send(&Msg::Reply { bytes }).unwrap();
            }
            let typed = seeded.typed();
            let input = Msg::Input {
                bytes: vec![b'k'; typed],
            };
            out.send_all(&[Msg::Ping { n: 2 }, input.clone(), Msg::Ping { n: 3 }])
                .unwrap();
            let mut jar = JarsEnd::of(theirs, &mut seeded);
            for _ in 0..seeded.below(9) {
                match seeded.below(12) {
                    0 => out.close(),
                    1 => out.abort(),
                    2 => out.cut(),
                    _ => jar.step(&mut seeded),
                }
            }
            // As a tab asks: a write in hand gets its time, then this end shuts.
            let never = out.input_never_went(Duration::ZERO) || out.input_never_went(HANG_GUARD);
            assert!(out.writing.lock().ended, "seed {seed}: the writer runs on");
            let (read, _) = jar.read_out();
            let mut rest = &read[..];
            let mut took = false;
            while let Ok(Some(msg)) = proto::read_msg(&mut rest) {
                took |= msg == input;
            }
            assert!(!(never && took), "seed {seed}: an input would go twice");
            again += usize::from(never);
            kept_back += usize::from(!never);
        }
        eprintln!("{again} of 3000 inputs go again, {kept_back} don't");
        assert!(again > 300, "premise: only {again} go again");
        assert!(kept_back > 300, "premise: only {kept_back} don't");
    }
}
