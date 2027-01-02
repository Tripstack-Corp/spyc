//! What was odd about an archive, and what that means we may do with it.
//!
//! The indexer counts oddities as it walks ([`IndexFacts`]); this turns them
//! into a [`Capability`] and a list of warnings. Pure — the numbers come in,
//! the verdict goes out.

use super::ArchiveFormat;
use super::index::{ArchiveIndex, Reject};
use crate::words::{counted, plural};

/// Everything unusual seen while indexing. Defaults to "nothing odd".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexFacts {
    /// Members dropped for a `..` component — the slip attempt.
    pub traversal_names: usize,
    /// Members dropped for having no usable name. The archive's own root isn't one.
    pub empty_names: usize,
    /// Members dropped for a NUL in the name.
    pub nul_names: usize,
    /// Members whose leading `/` was stripped (sloppy, not dangerous).
    pub absolute_names: usize,
    /// Members whose `\` separators were reinterpreted as `/`.
    pub backslash_names: usize,
    /// Members whose name claimed [`crate::archive::index::STAGING_RESERVED`],
    /// the staging directory spyc keeps its own copies under.
    pub reserved_names: usize,
    /// Members whose name collided with an earlier one (last won).
    pub duplicates: usize,
    /// Directories the archive omitted and we synthesized.
    pub implied_dirs: usize,
    /// Members that differ from another only by case or by how an accent is composed.
    pub case_collisions: usize,
    /// zip members we can't decrypt.
    pub encrypted: usize,
    /// zip members using a compression method we don't decode.
    pub unsupported_method: usize,
    /// tar hardlink members.
    pub hardlinks: usize,
    /// tar members that are neither file, dir, nor symlink (fifo, device), and
    /// sparse ones, whose stored bytes aren't the file's.
    pub specials: usize,
    /// Symlink members whose target escapes the mount: listed, never created on
    /// disk, and rebuilt from this index on write-back — see [`assess`] for why
    /// that last part is what keeps the mount writable. Only ever nonzero for a
    /// *streamed* mount; a seekable container extracts nothing at index time, so
    /// no link is attempted and none is refused.
    pub escaping_links: usize,
    /// Members whose destination was only reachable by traversing a symlink, so
    /// nothing was written for them. Distinct from [`Self::escaping_links`]: that
    /// counts a link we refused to *create*, this counts an ordinary member we
    /// refused to write *through* one.
    pub link_traversals: usize,
    /// Members whose own record or bytes can't be read. In a tar nothing after
    /// one is found.
    pub damaged: usize,
    /// The archive holds bytes that belong to no member: a program in front of a
    /// zip, a second tar after the first one's end.
    pub unlisted: bool,
    /// The index stops at the entry cap.
    pub capped: bool,
}

/// Of a tar with a header that can't be read, or that ends in a member.
const CUT: &str = "the archive is damaged, and entries after the damage aren't listed";

impl IndexFacts {
    pub const fn record_reject(&mut self, reject: Reject) {
        match reject {
            Reject::Traversal => self.traversal_names += 1,
            Reject::Empty => self.empty_names += 1,
            Reject::Nul => self.nul_names += 1,
            Reject::Reserved => self.reserved_names += 1,
        }
    }

    /// Members that never made it into the index at all.
    pub const fn skipped(&self) -> usize {
        self.traversal_names + self.empty_names + self.nul_names + self.reserved_names
    }

    /// tar members whose shape a rebuilt header can't reproduce.
    pub const fn unrebuildable(&self) -> usize {
        self.hardlinks + self.specials
    }
}

/// What spyc will let the user do with a mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    ReadWrite,
    /// Browsing and extracting are fine; repacking is refused, with this reason.
    ReadOnly(String),
}

impl Capability {
    pub const fn is_writable(&self) -> bool {
        matches!(self, Self::ReadWrite)
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::ReadWrite => None,
            Self::ReadOnly(why) => Some(why),
        }
    }
}

/// Decide whether a mount may be written back.
///
/// The rule is one idea: **a repack must be able to reproduce every member it
/// isn't deliberately changing.** Anything we dropped or merged on the way in
/// fails that, because rewriting the archive would silently lose it.
///
/// Encrypted and unknown-method zip members do *not* fail it: a write carries
/// the bytes a member is stored in ([`super::zip_parts`],
/// [`super::tar_parts`]), whether or not spyc can read them. A hardlink, a
/// device node or a sparse file in a tar fails it, as the index doesn't hold
/// one.
///
/// [`IndexFacts::escaping_links`] does not fail it either, which reads at first
/// like an inconsistency with `skipped()`: both are members spyc declined to
/// create on disk. The difference is that the rule is about **reproducing**, not
/// about extracting. A rejected name never entered the index, so a repack has
/// nothing to write; an escaping link is an index entry, and `write_tar` carries
/// it across from the tar, never from the staging tree it was kept out of. So it
/// round-trips, and refusing to write the archive would cost the user their edits
/// to protect a member that was never at risk. Pinned by `an_escaping_link_survives_a_repack_it_was_never_extracted_for`;
/// the day that stops holding, this exemption has to go with it.
pub fn assess(facts: &IndexFacts, format: ArchiveFormat) -> Capability {
    if facts.skipped() > 0 {
        return Capability::ReadOnly(format!(
            "{} had {} and {} skipped; rewriting would drop {}",
            counted(facts.skipped(), "item"),
            plural(facts.skipped(), "an unsafe path", "unsafe paths"),
            plural(facts.skipped(), "was", "were"),
            plural(facts.skipped(), "it", "them")
        ));
    }
    if facts.duplicates > 0 {
        return Capability::ReadOnly(format!(
            "{}; rewriting would drop the hidden copies",
            counted(facts.duplicates, "duplicate item name")
        ));
    }
    // Same rule as a skipped name: we declined to extract these, so a repack
    // can't be trusted to reproduce them. For a streamed mount the staged copy
    // was the only one outside the container, which makes the loss certain
    // rather than merely possible.
    if facts.link_traversals > 0 {
        return Capability::ReadOnly(format!(
            "{} {were} reachable only through a symlink and {were} not extracted; rewriting \
             would drop {}",
            counted(facts.link_traversals, "item"),
            plural(facts.link_traversals, "it", "them"),
            were = plural(facts.link_traversals, "was", "were")
        ));
    }
    if facts.capped {
        return Capability::ReadOnly(
            "spyc lists only part of it ([archive] max_entries); rewriting would drop the rest"
                .to_string(),
        );
    }
    if facts.damaged > 0 && format.is_tar() {
        return Capability::ReadOnly(format!("{CUT}; rewriting would drop it"));
    }
    if facts.damaged > 0 {
        return Capability::ReadOnly(format!(
            "{} can't be read; rewriting would drop what {}",
            counted(facts.damaged, "damaged item"),
            plural(facts.damaged, "it holds", "they hold")
        ));
    }
    if facts.unlisted {
        return Capability::ReadOnly(
            "it holds data that belongs to no item; rewriting would drop it".to_string(),
        );
    }
    if format.is_tar() && facts.unrebuildable() > 0 {
        return Capability::ReadOnly(format!(
            "{} {} spyc can't rebuild",
            counted(facts.unrebuildable(), "item"),
            plural(
                facts.unrebuildable(),
                "is a hardlink, a device node or another kind",
                "are hardlinks, device nodes or other kinds"
            )
        ));
    }
    Capability::ReadWrite
}

/// What a listing did with items' names: skipped, changed or shown once.
fn of_names(facts: &IndexFacts) -> Vec<String> {
    let mut out = Vec::new();
    if facts.traversal_names > 0 {
        out.push(format!(
            "{} skipped: `..` path traversal",
            counted(facts.traversal_names, "item")
        ));
    }
    if facts.empty_names + facts.nul_names > 0 {
        out.push(format!(
            "{} skipped: unusable name",
            counted(facts.empty_names + facts.nul_names, "item")
        ));
    }
    if facts.reserved_names > 0 {
        out.push(format!(
            "{} skipped: named spyc's reserved `{}` staging folder",
            counted(facts.reserved_names, "item"),
            crate::archive::index::STAGING_RESERVED
        ));
    }
    if facts.absolute_names > 0 {
        out.push(format!(
            "{} made relative",
            counted(facts.absolute_names, "absolute item path")
        ));
    }
    if facts.backslash_names > 0 {
        out.push(format!(
            "{} had `\\` read as a path separator; a name that meant a literal backslash is \
             shown split",
            counted(facts.backslash_names, "item")
        ));
    }
    if facts.duplicates > 0 {
        out.push(format!(
            "{}; showing the last",
            counted(facts.duplicates, "duplicate item name")
        ));
    }
    if facts.case_collisions > 0 {
        out.push(format!(
            "{} {} only by case or an accent's form",
            counted(facts.case_collisions, "item"),
            plural(facts.case_collisions, "differs", "differ")
        ));
    }
    out
}

/// Human-readable notes about a mount, for the mount flash and `:archive info`.
/// Empty when the archive is unremarkable.
pub fn warnings(facts: &IndexFacts, index: &ArchiveIndex) -> Vec<String> {
    let mut out = of_names(facts);
    if facts.encrypted > 0 {
        out.push(format!(
            "{} {} encrypted",
            counted(facts.encrypted, "item"),
            plural(facts.encrypted, "is", "are")
        ));
    }
    if facts.unsupported_method > 0 {
        out.push(format!(
            "{} {} an unsupported compression method",
            counted(facts.unsupported_method, "item"),
            plural(facts.unsupported_method, "uses", "use")
        ));
    }
    if facts.unrebuildable() > 0 {
        out.push(format!(
            "{} {} spyc doesn't list",
            facts.unrebuildable(),
            plural(
                facts.unrebuildable(),
                "hardlink, device or other item",
                "hardlinks, devices or other items"
            )
        ));
    }
    if facts.escaping_links > 0 {
        out.push(format!(
            "{} {} not created",
            counted(facts.escaping_links, "symlink"),
            plural(
                facts.escaping_links,
                "points outside the archive and was",
                "point outside the archive and were"
            )
        ));
    }
    if facts.link_traversals > 0 {
        out.push(format!(
            "{} reachable only through a symlink and not extracted",
            counted(facts.link_traversals, "item")
        ));
    }
    if facts.damaged > 0 && index.format.is_tar() {
        out.push(CUT.to_string());
    } else if facts.damaged > 0 {
        out.push(format!(
            "{} left out",
            counted(facts.damaged, "damaged item")
        ));
    }
    if facts.unlisted {
        out.push("data that belongs to no item".to_string());
    }
    if index.truncated {
        out.push(format!(
            "the list stops at {} items; the archive has more",
            index.entries.len()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_facts() -> IndexFacts {
        IndexFacts::default()
    }

    fn empty_index() -> ArchiveIndex {
        ArchiveIndex::empty(std::path::PathBuf::from("/src/a.zip"), ArchiveFormat::Zip)
    }

    #[test]
    fn an_ordinary_archive_is_writable() {
        assert_eq!(
            assess(&zip_facts(), ArchiveFormat::Zip),
            Capability::ReadWrite
        );
        assert_eq!(
            assess(&zip_facts(), ArchiveFormat::Tar),
            Capability::ReadWrite
        );
    }

    /// The core rule: if we dropped a member on the way in, we must not rewrite
    /// the archive — the rewrite would make the loss permanent.
    #[test]
    fn skipped_members_make_a_mount_read_only() {
        let facts = IndexFacts {
            traversal_names: 2,
            ..Default::default()
        };
        let cap = assess(&facts, ArchiveFormat::Zip);
        assert!(!cap.is_writable());
        assert!(cap.reason().unwrap().contains("unsafe paths"));
    }

    #[test]
    fn duplicate_names_make_a_mount_read_only() {
        let facts = IndexFacts {
            duplicates: 1,
            ..Default::default()
        };
        assert!(!assess(&facts, ArchiveFormat::Zip).is_writable());
    }

    /// A zip repack copies untouched members as compressed bytes, so members we
    /// cannot *read* still survive a rewrite — no reason to refuse the write.
    #[test]
    fn unreadable_zip_members_do_not_block_writing() {
        let facts = IndexFacts {
            encrypted: 3,
            unsupported_method: 1,
            ..Default::default()
        };
        assert_eq!(assess(&facts, ArchiveFormat::Zip), Capability::ReadWrite);
    }

    /// tar members are rebuilt from captured fields, and those fields cannot
    /// express a hardlink or a device node.
    #[test]
    fn unrebuildable_tar_members_make_a_mount_read_only() {
        let facts = IndexFacts {
            hardlinks: 1,
            ..Default::default()
        };
        for format in [
            ArchiveFormat::Tar,
            ArchiveFormat::TarGz,
            ArchiveFormat::TarZst,
        ] {
            let cap = assess(&facts, format);
            assert!(!cap.is_writable(), "{format:?}");
            assert!(cap.reason().unwrap().contains("1 item is a hardlink"));
        }
        // The same members in a zip are impossible, and the rule doesn't apply.
        assert!(assess(&facts, ArchiveFormat::Zip).is_writable());
    }

    #[test]
    fn cosmetic_fixups_do_not_block_writing() {
        let facts = IndexFacts {
            absolute_names: 4,
            backslash_names: 9,
            implied_dirs: 12,
            case_collisions: 1,
            ..Default::default()
        };
        assert_eq!(assess(&facts, ArchiveFormat::Zip), Capability::ReadWrite);
    }

    #[test]
    fn an_unremarkable_archive_warns_about_nothing() {
        let index = empty_index();
        assert_eq!(warnings(&zip_facts(), &index), [] as [String; 0]);
    }

    #[test]
    fn every_oddity_is_reported_once() {
        let index = empty_index();
        let facts = IndexFacts {
            traversal_names: 1,
            empty_names: 1,
            nul_names: 1,
            reserved_names: 1,
            absolute_names: 1,
            backslash_names: 1,
            duplicates: 1,
            implied_dirs: 1,
            case_collisions: 1,
            encrypted: 1,
            unsupported_method: 1,
            hardlinks: 1,
            specials: 1,
            escaping_links: 1,
            link_traversals: 1,
            damaged: 1,
            unlisted: true,
            // The index says this one, below.
            capped: true,
        };
        let notes = warnings(&facts, &index);
        // Empty + NUL names share a line; implied dirs are normal and silent.
        assert_eq!(notes.len(), 14, "{notes:#?}");
        assert!(notes.iter().any(|n| n.contains("damaged")));
        assert!(notes.iter().any(|n| n.contains("traversal")));
        assert!(notes.iter().any(|n| n.contains("unusable name")));
        assert!(notes.iter().any(|n| n.contains("reserved")));
        assert!(notes.iter().any(|n| n.contains("only by case")));
        assert!(notes.iter().any(|n| n.contains("encrypted")));
        assert!(
            notes
                .iter()
                .any(|n| n.contains("reachable only through a symlink")),
            "a refused member must be reported, not just counted"
        );
    }

    /// A member we declined to extract is the same problem as one we dropped for
    /// an unsafe name: the repack has nothing to reproduce it from.
    #[test]
    fn a_member_refused_for_traversing_a_link_blocks_write_back() {
        let facts = IndexFacts {
            link_traversals: 1,
            ..IndexFacts::default()
        };
        let verdict = assess(&facts, ArchiveFormat::TarGz);
        assert!(!verdict.is_writable());
        assert!(
            verdict.reason().is_some_and(|r| r.contains("symlink")),
            "the refusal must say why: {verdict:?}"
        );
    }

    #[test]
    fn truncation_is_always_worth_saying() {
        let mut index = empty_index();
        index.truncated = true;
        let notes = warnings(&zip_facts(), &index);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("the list stops at"));
    }
}
