//! Why a program wasn't started: no `spyc-jar` to run it ([`NoUsableJar`]),
//! which callers know by its type.

/// No `spyc-jar` this session can start: none beside spyc, one that can't
/// run, or another build's. A tab or capture fails with it, saying what to do.
#[derive(Debug)]
pub struct NoUsableJar(pub String);

impl std::fmt::Display for NoUsableJar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = super::welcome::CHECK_INSTALL;
        write!(f, "no usable spyc-jar: {}. {hint}", self.0)
    }
}

impl std::error::Error for NoUsableJar {}
