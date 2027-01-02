//! Counts in words: "1 file", "3 files", and the verb that goes with them.

use std::fmt::Display;

/// Whichever of `one` and `many` goes with `n`.
pub fn plural<'a>(n: impl PartialEq + From<u8>, one: &'a str, many: &'a str) -> &'a str {
    if n == 1.into() { one } else { many }
}

/// `n` of `one`, a word that takes an "s" for more than one.
pub fn counted(n: impl Copy + Display + PartialEq + From<u8>, one: &str) -> String {
    format!("{n} {one}{}", plural(n, "", "s"))
}

/// "there is" or "there are", whichever goes with `n`.
pub fn there(n: usize) -> &'static str {
    plural(n, "there is", "there are")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_takes_the_word_that_goes_with_it() {
        assert_eq!(counted(0_usize, "file"), "0 files");
        assert_eq!(counted(1_u64, "file"), "1 file");
        assert_eq!(counted(2_u32, "file"), "2 files");
        assert_eq!(plural(1_usize, "is", "are"), "is");
        assert_eq!(plural(0_usize, "is", "are"), "are");
        assert_eq!(there(1), "there is");
    }
}
