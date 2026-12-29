//! Whether the group in front of a tab is macOS's own bash at its prompt, which
//! never asks for paste marks. So marks that are on aren't its, nor does a shell
//! that asked and then ran it, or gave way to it by `exec`, speak for it
//! ([`super::held_paste`]).
//!
//! It is known by its file: `/bin/sh` runs `/bin/bash` too, and a bash from
//! elsewhere is a recent one, which asks. It is at a prompt only if it was given
//! no script or command. What it runs at its prompt has a group of its own, led
//! by a program, or by a copy of the bash that never became one, as for
//! `(read x)`: that copy reads its paste.
//!
//! A program in `$(…)` or its startup files is in the bash's own group. While the
//! marks are on they may be that program's (`$(fzf)`), and a paste is for it.
//! While they are off it is taken for one that helps to make the prompt
//! (`PS1='$(git …)'`): the bash would run the paste a moment later.
//!
//! Anything that can't be read is no such bash. Nor is one on another host,
//! whose jar says neither its file nor who is in its group, nor any elsewhere
//! than on macOS.

/// Whether that bash is in front now, with the marks on or off, in the terminal of
/// group `said`, the last said to be there. A jar looks again only once something is
/// printed or sent, so a bash that starts, or a `cat` run from it, is in front unsaid.
#[cfg(target_os = "macos")]
pub(super) fn reads_in_front(said: u32, marks_on: bool) -> bool {
    crate::proc_group::in_front_of(said).is_some_and(|now| never_asks(now, marks_on))
}

#[cfg(not(target_os = "macos"))]
pub(super) const fn reads_in_front(_said: u32, _marks_on: bool) -> bool {
    false
}

/// Whether group `group`, with the marks on or off, is that bash at a prompt.
#[cfg(target_os = "macos")]
pub(super) fn never_asks(group: u32, marks_on: bool) -> bool {
    let bash = std::path::Path::new("/bin/bash");
    if super::jar::image::exe(group).is_none_or(|file| file != bash)
        || (marks_on && crate::proc_group::group_pids(group) != [group])
        || !crate::proc_group::became_a_program(group)
    {
        return false;
    }
    let members = crate::proc_group::members(group);
    (members.iter().find(|member| member.pid == group))
        .and_then(|leader| leader.argv.split_first())
        .is_some_and(|(_, args)| super::runs_input::bash_reads_the_terminal(args))
}
