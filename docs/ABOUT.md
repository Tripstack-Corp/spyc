# spyc — about

Your files, agents and builds in one place, for the terminally inclined.

Starting on SGI IRIX boxes in the 90s, I never really left the terminal except
as management duties necessitated. My editor is vim and unlikely to change -
it's just as natural as breathing now. What has changed though is that agents
now write most of the code.

However, the tooling felt lacking to me: either a chat window with a file tree
bolted on, or me pasting paths into a prompt like a meat puppet.

Spyc is the IDE I always wanted and now I could assemble it! The top pane is a
file commander in the Norton Commander tradition (and inspired by my VFX days
working with SideFX's Houdini): hjkl, marks, yanks and vi-bindings by default
everywhere.

The bottom pane is a full pty (thanks Ghostty!) with tabs where the agents
live. A built-in pager renders markdown and git diffs, so you can easily keep
up with what your agents are delivering.

spyc is fully "agent-aware": it helps you manage projects and worktrees, shows
which agent needs your attention and generally makes context switching and
tracking survivable when dealing with dozens of agents and remote shells, etc.

## Implementation

Built in Rust to have a lightweight, portable core. I wanted the file commander
to be portable and easily deployable to various production systems. To keep
things simple there is no async runtime. spyc has an MVU architecture with a
single event loop and std threads for anything slow. As much as possible is
kept as native Rust.

The agents build it but you need to own it.

The code was written by agents. I review everything (to a reasonable extent — I
am NOT a Rust native). Quality is enforced through several layers of testing
and controls. If you do see something smelly please do let me know!

## The fine print

BSD-3-Clause. No telemetry. No accounts. This is not my day job; it is the
tool I do my day job with. Releases are signed, and the signing chain is
documented in SECURITY.md.

Built for my own workflow and dogfooded daily, but happy to extend it for your
work too. Check the ROADMAP or file an Issue on GitHub.

I hope spyc makes your coding a bit more enjoyable!

## The name

Rhymes with spicy. It's spy (a loving clone of spy from SideFX Software) plus
Claude: spy + c == spyc. Thus the fun spice session names and default colour
scheme.
