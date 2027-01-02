//! `spyc --licenses`: the notices of everything built into spyc and spyc-jar,
//! the same `THIRD-PARTY-LICENSES` a release archive carries.
//!
//! `make licences` writes that file, and a gzip of it that `build.rs` embeds
//! where `SPYC_LICENCES` names it, as release.yml does. Any other build holds
//! none, and says where the file is.

use std::io::{self, Write};

const PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licences.gz"));

/// `spyc --licenses`.
pub fn print() -> anyhow::Result<()> {
    Ok(write_to(&mut io::stdout().lock(), PACKED)?)
}

/// Writes the notices in `packed` to `out`. An empty one is an error that says
/// where they are.
fn write_to(out: &mut impl Write, packed: &[u8]) -> io::Result<()> {
    if packed.is_empty() {
        return Err(io::Error::other(
            "this build of spyc doesn't hold its licence notices: they are in \
             THIRD-PARTY-LICENSES, in each release's archive at \
             https://github.com/Tripstack-Corp/spyc/releases",
        ));
    }
    match io::copy(&mut flate2::read::GzDecoder::new(packed), out).and_then(|_| out.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    fn packed(text: &str) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::best());
        gz.write_all(text.as_bytes()).expect("packed");
        gz.finish().expect("packed")
    }

    #[test]
    fn the_notices_are_printed_as_the_file_has_them() {
        let text = "PARTS\n\n© somebody\n".repeat(9000);
        let mut said = Vec::new();
        write_to(&mut said, &packed(&text)).expect("written");
        assert!(said == text.as_bytes(), "{} bytes", said.len());
    }

    #[test]
    fn a_build_without_them_says_where_they_are() {
        let mut said = Vec::new();
        let e = write_to(&mut said, b"").expect_err("it has nothing to print");
        assert!(e.to_string().contains("THIRD-PARTY-LICENSES"), "{e}");
        assert_eq!(said, b"");
    }

    /// As when it is read in a pager that quits before the end.
    #[test]
    fn a_reader_that_leaves_early_is_no_failure() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        write_to(&mut Gone, &packed("PARTS\n")).expect("no failure");
    }

    #[test]
    fn the_command_line_has_it_and_its_help_says_so() {
        use clap::{CommandFactory as _, Parser as _};
        crate::Cli::try_parse_from(["spyc", "--licenses"]).expect("spyc takes it");
        let help = crate::Cli::command().render_long_help().to_string();
        assert!(help.contains("--licenses"), "{help}");
    }
}
