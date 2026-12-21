//! A spyc's word for itself to the jars it owns (`owner_spyc`, #2182):
//! `PID#INSTANCE@HOST`, its pid in decimal, its instance in hex, its host
//! last (owner ruling 77). Written and read here alone, a leaf that
//! `tests/jar_remote.rs` includes too, so a jar's word read through an ssh
//! forward is read as spyc reads it.

/// A spyc as it names itself to a jar.
#[derive(Debug, Clone, Copy)]
pub struct Spyc<'a> {
    pub pid: u32,
    pub instance: u64,
    pub host: &'a str,
}

impl Spyc<'_> {
    /// Its word: `PID#INSTANCE@HOST`.
    pub fn word(&self) -> String {
        format!("{}#{:016x}@{}", self.pid, self.instance, self.host)
    }
}

/// What an owner's word says of that owner, to one spyc.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// That spyc: its pid, its instance and its host. A word with no
    /// instance, `PID@HOST` from a spyc before owner ruling 77, is that
    /// spyc's by its pid and host, as it was before the ruling: an
    /// `:upgrade` in place from such a build leaves the word on the jars its
    /// earlier image still holds.
    Me,
    /// Another spyc on its host, by its pid when the word gives one, and its
    /// instance: one with another pid, or with its pid and another instance.
    Another(Option<u32>, Instance),
    /// A spyc on another host, or a word that names no host.
    Elsewhere,
}

/// The instance a spyc's word, or a handover, names (owner ruling 77).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instance {
    /// None: a word from before owner ruling 77, `PID@HOST`, or a
    /// predecessor that passed none (a build before owner ruling 88).
    Unnamed,
    /// This one, read from its hex.
    Named(u64),
    /// One that isn't hex: no spyc's.
    Unreadable,
}

/// A spyc's `PID#INSTANCE`, or `PID` from before owner ruling 77: its pid,
/// when it is one, and its instance.
pub fn named(named: &str) -> (Option<u32>, Instance) {
    let (pid, instance) = match named.split_once('#') {
        Some((pid, instance)) => (
            pid,
            u64::from_str_radix(instance, 16).map_or(Instance::Unreadable, Instance::Named),
        ),
        None => (named, Instance::Unnamed),
    };
    (pid.parse::<u32>().ok(), instance)
}

/// What `word` says of its owner to `me`.
pub fn read(word: &str, me: Spyc<'_>) -> Read {
    let Some((spyc, host)) = word.split_once('@') else {
        return Read::Elsewhere;
    };
    if host != me.host {
        return Read::Elsewhere;
    }
    let (pid, instance) = named(spyc);
    let same_instance =
        matches!(instance, Instance::Unnamed) || instance == Instance::Named(me.instance);
    if pid == Some(me.pid) && same_instance {
        Read::Me
    } else {
        Read::Another(pid, instance)
    }
}
