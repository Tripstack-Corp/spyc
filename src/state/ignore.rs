//! The ignore masks: groups of glob patterns (dotfiles and build artifacts by
//! default) that a listing hides while their mask is on.

use glob::Pattern;

/// A single ignore mask: a list of glob patterns plus an on/off switch.
#[derive(Debug, Clone)]
pub struct Mask {
    pub patterns: Vec<Pattern>,
    pub enabled: bool,
}

impl Mask {
    pub fn new(patterns: &[&str], enabled: bool) -> Self {
        let patterns = patterns
            .iter()
            .filter_map(|p| Pattern::new(p).ok())
            .collect();
        Self { patterns, enabled }
    }

    pub fn matches(&self, name: &str) -> bool {
        self.patterns.iter().any(|p| p.matches(name))
    }
}

/// Two independent ignore masks, like spy's `ignoremask[1]` / `ignoremask[2]`.
/// Mask 1 defaults to "dotfiles"; Mask 2 defaults to "build artifacts".
#[derive(Debug, Clone)]
pub struct IgnoreMasks {
    pub mask1: Mask,
    pub mask2: Mask,
}

/// Both built-in masks start on, so the listing isn't cluttered.
const BUILTIN_ON: bool = true;

/// Whether mask `group` (1 or 2) starts on, as [`IgnoreMasks::apply_config`]
/// leaves it: the built-in default, unless `[[ignore_masks]]` configures that
/// group, in which case on if any of its entries is.
pub fn default_enabled(configs: &[crate::config::IgnoreMask], group: u8) -> bool {
    let mut entries = configs.iter().filter(|m| m.group == group).peekable();
    if entries.peek().is_none() {
        BUILTIN_ON
    } else {
        entries.any(|m| m.enabled)
    }
}

impl Default for IgnoreMasks {
    fn default() -> Self {
        Self {
            // Dotfiles.
            mask1: Mask::new(&[".*"], BUILTIN_ON),
            // Build/VCS artifacts. Flip off with `o` when you need to see
            // them.
            mask2: Mask::new(
                &[
                    "*.o",
                    "*.pyc",
                    "target",
                    "node_modules",
                    ".git",
                    "CVS",
                    "RCS",
                    "Makedepend",
                    "tags",
                ],
                BUILTIN_ON,
            ),
        }
    }
}

impl IgnoreMasks {
    pub fn hides(&self, name: &str) -> bool {
        self.hiding(name).next().is_some()
    }

    /// The masks that hide `name`, by number: each has to be off for it to show.
    pub fn hiding(&self, name: &str) -> impl Iterator<Item = u8> {
        [(1, &self.mask1), (2, &self.mask2)]
            .into_iter()
            .filter(move |(_, mask)| mask.enabled && mask.matches(name))
            .map(|(n, _)| n)
    }

    pub const fn toggle_mask1(&mut self) {
        self.mask1.enabled = !self.mask1.enabled;
    }

    pub const fn toggle_mask2(&mut self) {
        self.mask2.enabled = !self.mask2.enabled;
    }

    /// Replace a group's built-in patterns with the `[[ignore_masks]]`
    /// entries from `.spycrc.toml`. When multiple entries target the same
    /// group, their patterns are unioned and `enabled = any(enabled)`.
    /// Groups without any config entry keep their built-in defaults.
    pub fn apply_config(&mut self, configs: &[crate::config::IgnoreMask]) {
        let group1: Vec<&crate::config::IgnoreMask> =
            configs.iter().filter(|m| m.group == 1).collect();
        let group2: Vec<&crate::config::IgnoreMask> =
            configs.iter().filter(|m| m.group == 2).collect();

        if !group1.is_empty() {
            let pats: Vec<&str> = group1
                .iter()
                .flat_map(|m| m.patterns.iter().map(String::as_str))
                .collect();
            self.mask1 = Mask::new(&pats, default_enabled(configs, 1));
        }
        if !group2.is_empty() {
            let pats: Vec<&str> = group2
                .iter()
                .flat_map(|m| m.patterns.iter().map(String::as_str))
                .collect();
            self.mask2 = Mask::new(&pats, default_enabled(configs, 2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_matches_glob() {
        let m = Mask::new(&["*.o", "*.pyc"], true);
        assert!(m.matches("foo.o"));
        assert!(m.matches("bar.pyc"));
        assert!(!m.matches("foo.rs"));
    }

    #[test]
    fn mask_matches_dotfiles() {
        let m = Mask::new(&[".*"], true);
        assert!(m.matches(".git"));
        assert!(m.matches(".bashrc"));
        assert!(!m.matches("README"));
    }

    #[test]
    fn invalid_patterns_are_skipped() {
        // Unclosed bracket is an invalid glob
        let m = Mask::new(&["[invalid", "*.txt"], true);
        assert!(m.matches("foo.txt"));
        // The invalid pattern was silently dropped
        assert!(!m.matches("[invalid"));
    }

    #[test]
    fn default_masks_hide_dotfiles_and_artifacts() {
        let masks = IgnoreMasks::default();
        assert!(masks.hides(".git"));
        assert!(masks.hides(".bashrc"));
        assert!(masks.hides("foo.o"));
        assert!(masks.hides("node_modules"));
        assert!(!masks.hides("README.md"));
        assert!(!masks.hides("Cargo.toml"));
    }

    #[test]
    fn each_mask_that_hides_a_name_is_given() {
        let mut masks = IgnoreMasks::default();
        let hiding = |masks: &IgnoreMasks, name| masks.hiding(name).collect::<Vec<_>>();
        assert_eq!(hiding(&masks, ".bashrc"), [1]);
        assert_eq!(hiding(&masks, "foo.o"), [2]);
        assert_eq!(hiding(&masks, ".git"), [1, 2]);
        assert_eq!(hiding(&masks, "README"), [0; 0]);
        masks.toggle_mask1();
        assert_eq!(hiding(&masks, ".git"), [2]);
    }

    #[test]
    fn toggle_mask1() {
        let mut masks = IgnoreMasks::default();
        assert!(masks.mask1.enabled);
        masks.toggle_mask1();
        assert!(!masks.mask1.enabled);
        // With mask1 off, dotfiles not matched by mask2 become visible
        assert!(!masks.hides(".bashrc"));
        // .git is in mask2's list too, so it stays hidden
        assert!(masks.hides(".git"));
        // mask2 still active
        assert!(masks.hides("foo.o"));
    }

    #[test]
    fn toggle_mask2() {
        let mut masks = IgnoreMasks::default();
        assert!(masks.mask2.enabled);
        masks.toggle_mask2();
        assert!(!masks.mask2.enabled);
        // Build artifacts visible now
        assert!(!masks.hides("foo.o"));
        assert!(!masks.hides("node_modules"));
        // mask1 still active
        assert!(masks.hides(".hidden"));
    }

    #[test]
    fn hides_requires_enabled() {
        let mut masks = IgnoreMasks::default();
        masks.toggle_mask1();
        masks.toggle_mask2();
        // Both off — nothing hidden
        assert!(!masks.hides(".git"));
        assert!(!masks.hides("foo.o"));
    }

    /// A mask starts on unless its group is configured, and then on if any of
    /// that group's entries is. Checked against values, not against
    /// `apply_config`, which calls this and would agree with any answer.
    #[test]
    fn default_enabled_follows_the_configured_groups() {
        let entry = |group, enabled| crate::config::IgnoreMask {
            group,
            patterns: vec!["*.tmp".into()],
            enabled,
        };
        for (configs, want) in [
            (vec![], (true, true)),
            (vec![entry(1, false)], (false, true)),
            (vec![entry(2, true), entry(2, false)], (true, true)),
            (vec![entry(1, false), entry(2, false)], (false, false)),
        ] {
            let got = (default_enabled(&configs, 1), default_enabled(&configs, 2));
            assert_eq!(got, want, "{configs:?}");
        }
    }

    #[test]
    fn apply_config_replaces_group() {
        let mut masks = IgnoreMasks::default();
        let configs = vec![crate::config::IgnoreMask {
            group: 1,
            patterns: vec!["*.log".to_string()],
            enabled: true,
        }];
        masks.apply_config(&configs);
        // mask1 now matches .log, not dotfiles
        assert!(masks.hides("app.log"));
        // .bashrc was only in mask1 (dotfile pattern), now gone
        assert!(!masks.hides(".bashrc"));
        // .git is still in mask2's explicit list
        assert!(masks.hides(".git"));
        // mask2 unchanged
        assert!(masks.hides("foo.o"));
    }

    #[test]
    fn apply_config_unions_same_group() {
        let mut masks = IgnoreMasks::default();
        let configs = vec![
            crate::config::IgnoreMask {
                group: 2,
                patterns: vec!["*.log".to_string()],
                enabled: false,
            },
            crate::config::IgnoreMask {
                group: 2,
                patterns: vec!["*.tmp".to_string()],
                enabled: true,
            },
        ];
        masks.apply_config(&configs);
        // enabled = any(enabled) = true
        assert!(masks.mask2.enabled);
        assert!(masks.hides("app.log"));
        assert!(masks.hides("data.tmp"));
    }

    #[test]
    fn apply_config_no_entries_keeps_defaults() {
        let mut masks = IgnoreMasks::default();
        masks.apply_config(&[]);
        // Defaults still active
        assert!(masks.hides(".git"));
        assert!(masks.hides("foo.o"));
    }

    // ── property tests ────────────────────────────────────────────
    //
    // The Mask wrapper has two invariants on top of the underlying
    // glob crate: a multi-pattern Mask is the union of single-pattern
    // Masks, and a literal name (no glob meta-chars) used as a
    // pattern always matches itself.

    /// Filename-safe characters that are *not* glob meta. `*?[]\` are
    /// excluded so the produced strings parse as literal globs and
    /// match themselves verbatim.
    const PROP_NAME_REGEX: &str = "[a-zA-Z0-9._-]{1,16}";

    proptest::proptest! {
        /// `Mask::matches` is the union over the patterns: if any
        /// single-pattern Mask matches, the multi-pattern Mask matches.
        #[test]
        fn mask_is_union_of_single_pattern_masks(
            patterns in proptest::collection::vec(PROP_NAME_REGEX, 0..5),
            name in PROP_NAME_REGEX,
        ) {
            let pat_refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
            let combined = Mask::new(&pat_refs, true);
            let any_singleton = patterns
                .iter()
                .any(|p| Mask::new(&[p.as_str()], true).matches(&name));
            proptest::prop_assert_eq!(combined.matches(&name), any_singleton);
        }

        /// A literal pattern (no glob meta-chars) always matches itself.
        #[test]
        fn literal_pattern_self_matches(name in PROP_NAME_REGEX) {
            let m = Mask::new(&[name.as_str()], true);
            proptest::prop_assert!(m.matches(&name));
        }
    }
}
