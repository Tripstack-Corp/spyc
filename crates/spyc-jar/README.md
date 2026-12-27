# spyc-jar

Internal to [spyc](https://github.com/Tripstack-Corp/spyc): the process that
holds one pane's program and its terminal, so the program outlives spyc.

**This crate's Rust API isn't a public interface.** It is published because
`cargo install spyc` needs it to build the `spyc-jar` binary. Its version is
spyc's, every release may change any of it, and spyc asks for exactly its own.
To use jars, install spyc.

What does stay the same is what a running jar says on its socket, version 1 of
its protocol, which is frozen:
[`docs/JAR_PROTOCOL.md`](https://github.com/Tripstack-Corp/spyc/blob/main/docs/JAR_PROTOCOL.md)
describes it and links to its format, byte for byte.
