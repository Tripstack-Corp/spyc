//! What macOS has beside a file's mode. A flag (Finder's Locked, append-only) or an
//! ACL that denies its removal keeps a file where it is, though its folder may be
//! written to. A copy may have either from the first, from the file it is of or from
//! its folder, and could then be neither renamed into place nor removed.
//!
//! And a folder's ACL gives entries to what is made in it, which a file made a folder
//! deeper would not get, or not all of them: the folder a copy makes its files in
//! gives what the one it is in does ([`gives_as`]).
//!
//! Linux has none of the first, and gives a folder in another the whole of its default
//! ACL. There, what a file that is replaced has beside its bytes and its mode is to
//! stay ([`as_if_written_into`]).

#[cfg(not(target_os = "macos"))]
pub use elsewhere::*;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CString, c_char, c_int, c_uint, c_void};
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd as _;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::path::Path;

    /// The flags that refuse a rename or a removal.
    const STOPS: c_uint =
        libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND;

    /// `ACL_TYPE_EXTENDED` in `sys/acl.h`, the one kind macOS has.
    const EXTENDED: c_int = 0x100;
    /// `ACL_EXTENDED_ALLOW`.
    const ALLOW: c_int = 1;
    /// `ACL_DELETE`.
    const DELETE: u64 = 1 << 4;
    /// `ACL_ENTRY_INHERITED`: the entry came from the folder.
    const INHERITED: c_int = 1 << 4;
    /// `ACL_ENTRY_FILE_INHERIT` and `ACL_ENTRY_DIRECTORY_INHERIT`.
    const GIVEN_ON: [c_int; 2] = [1 << 5, 1 << 6];
    /// `ACL_ENTRY_ONLY_INHERIT`: it says nothing of the folder itself.
    const ONLY_GIVEN_ON: c_int = 1 << 8;
    /// `ACL_LAST_ENTRY`, as a place for a new one.
    const LAST: c_int = -2;

    // `sys/acl.h` and `membership.h`, which the `libc` crate leaves out. An `acl_t`, an
    // `acl_entry_t` and an `acl_flagset_t` are pointers.
    unsafe extern "C" {
        fn acl_get_file(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_get_link_np(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_set_link_np(path: *const c_char, kind: c_int, acl: *mut c_void) -> c_int;
        fn acl_set_fd(fd: c_int, acl: *mut c_void) -> c_int;
        fn acl_init(count: c_int) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> c_int;
        fn acl_get_entry(acl: *mut c_void, which: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_create_entry_np(
            acl: *mut *mut c_void,
            entry: *mut *mut c_void,
            place: c_int,
        ) -> c_int;
        fn acl_copy_entry(to: *mut c_void, from: *mut c_void) -> c_int;
        fn acl_get_flagset_np(of: *mut c_void, flags: *mut *mut c_void) -> c_int;
        fn acl_get_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
        fn acl_add_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
        fn acl_set_tag_type(entry: *mut c_void, tag: c_int) -> c_int;
        fn acl_set_qualifier(entry: *mut c_void, of: *const c_void) -> c_int;
        fn acl_set_permset_mask_np(entry: *mut c_void, mask: u64) -> c_int;
        fn mbr_uid_to_uuid(uid: libc::uid_t, uuid: *mut u8) -> c_int;
    }

    /// An ACL the system allocated.
    struct Acl(*mut c_void);

    impl Acl {
        /// That of the file, folder or link at `path`.
        fn of(path: &CString) -> Option<Self> {
            // SAFETY: `path` is a C string for the length of the call.
            let acl = unsafe { acl_get_link_np(path.as_ptr(), EXTENDED) };
            (!acl.is_null()).then_some(Self(acl))
        }

        /// That of the folder at `path`, or that a link there leads to.
        fn of_folder(path: &CString) -> Option<Self> {
            // SAFETY: `path` is a C string for the length of the call.
            let acl = unsafe { acl_get_file(path.as_ptr(), EXTENDED) };
            (!acl.is_null()).then_some(Self(acl))
        }

        fn empty() -> Option<Self> {
            // SAFETY: it takes a number and returns a new ACL, or null.
            let acl = unsafe { acl_init(0) };
            (!acl.is_null()).then_some(Self(acl))
        }

        /// One that lets this user remove what has it, and says nothing more.
        fn removable() -> Option<Self> {
            let mut acl = Self::empty()?;
            acl.allow_removal().then_some(acl)
        }

        /// Whether `path` has it now.
        fn set(&self, path: &CString) -> bool {
            // SAFETY: `path` is a C string and `self` an ACL, for the length of the call.
            unsafe { acl_set_link_np(path.as_ptr(), EXTENDED, self.0) == 0 }
        }

        fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
            (0..).map_while(|n| {
                let mut entry = std::ptr::null_mut();
                // SAFETY: `self` is an ACL and `entry` there to be written. One past the
                // last is refused.
                let got = unsafe { acl_get_entry(self.0, n, &raw mut entry) };
                (got == 0).then_some(Entry(entry, std::marker::PhantomData))
            })
        }

        /// A new entry, at `place`.
        fn add(&mut self, place: c_int) -> Option<Entry<'_>> {
            let mut entry = std::ptr::null_mut();
            // SAFETY: `self` is an ACL, which this may move, and `entry` is there to be
            // written.
            let made = unsafe { acl_create_entry_np(&raw mut self.0, &raw mut entry, place) };
            (made == 0).then_some(Entry(entry, std::marker::PhantomData))
        }

        /// Add `entry`, another ACL's, last.
        fn take(&mut self, entry: &Entry) -> Option<Entry<'_>> {
            let new = self.add(LAST)?;
            // SAFETY: both are entries, each of an ACL that is there.
            let copied = unsafe { acl_copy_entry(new.0, entry.0) };
            (copied == 0).then_some(new)
        }

        /// Let this user remove what has it, before all else it says: the first entry
        /// that speaks of something settles it.
        fn allow_removal(&mut self) -> bool {
            let mut me = [0_u8; 16];
            // SAFETY: `me` is as long as a `uuid_t`.
            let known =
                unsafe { mbr_uid_to_uuid(rustix::process::geteuid().as_raw(), me.as_mut_ptr()) };
            let Some(entry) = (known == 0).then(|| self.add(0)).flatten() else {
                return false;
            };
            // SAFETY: `entry` is an entry of `self`, and `me` a whole `uuid_t`.
            unsafe {
                acl_set_tag_type(entry.0, ALLOW) == 0
                    && acl_set_qualifier(entry.0, me.as_ptr().cast()) == 0
                    && acl_set_permset_mask_np(entry.0, DELETE) == 0
            }
        }
    }

    impl Drop for Acl {
        fn drop(&mut self) {
            // SAFETY: the system made it for `Self`, and it is freed once.
            unsafe { acl_free(self.0) };
        }
    }

    /// One of an ACL's entries, there as long as that is.
    struct Entry<'a>(*mut c_void, std::marker::PhantomData<&'a Acl>);

    impl Entry<'_> {
        fn flags(&self) -> Option<*mut c_void> {
            let mut flags = std::ptr::null_mut();
            // SAFETY: `self` is an entry, and `flags` there to be written.
            let got = unsafe { acl_get_flagset_np(self.0, &raw mut flags) };
            (got == 0).then_some(flags)
        }

        fn is(&self, flag: c_int) -> bool {
            // SAFETY: the flags are those of `self`, which is there.
            let set = |flags| unsafe { acl_get_flag_np(flags, flag) == 1 };
            self.flags().is_some_and(set)
        }

        fn make(&self, flag: c_int) {
            if let Some(flags) = self.flags() {
                // SAFETY: the flags are those of `self`, which is there.
                unsafe { acl_add_flag_np(flags, flag) };
            }
        }
    }

    fn c_path(path: &Path) -> Option<CString> {
        CString::new(path.as_os_str().as_bytes()).ok()
    }

    /// What [`let_go`] took off a file, to give back.
    pub struct Kept {
        /// The file itself, whatever is at its name by then.
        file: File,
        flags: Option<c_uint>,
        acl: Option<Acl>,
    }

    /// Take off what is at `path`, never followed as a link, all that would refuse
    /// its rename or removal. `None` when nothing was there, and when it can't be
    /// given back: it can't be opened. With `had`, it was let be removed before, and
    /// that is what it had then. It is so throughout, for a signal's handler.
    ///
    /// Finder's Hidden isn't taken off, but a rename on exFAT loses it.
    pub fn let_go(path: &Path, had: Option<Had>) -> Option<Kept> {
        let flags = std::fs::symlink_metadata(path).ok()?.st_flags();
        let at = c_path(path)?;
        if flags & STOPS != 0 {
            // SAFETY: `at` is a C string for the length of the call.
            unsafe { libc::lchflags(at.as_ptr(), flags & !STOPS) };
        }
        let flags = (flags & (STOPS | libc::UF_HIDDEN) != 0).then_some(flags);
        let acl = had.map(|had| had.acl).or_else(|| {
            let acl = Acl::of(&at)?;
            if let Some(free) = Acl::removable().or_else(Acl::empty) {
                free.set(&at);
            }
            Some(acl)
        });
        if flags.is_none() && acl.is_none() {
            return None;
        }
        let file = itself(path)?;
        Some(Kept { file, flags, acl })
    }

    /// What is at `path`, a link too, open.
    fn itself(path: &Path) -> Option<File> {
        let mut options = File::options();
        options.read(true);
        options.custom_flags(libc::O_SYMLINK | libc::O_NONBLOCK);
        options.open(path).ok()
    }

    impl Kept {
        /// Give the file back what was taken off it, wherever it is now. One the disk
        /// refuses it to is whole all the same.
        pub fn give_back(self) {
            let fd = self.file.as_raw_fd();
            if let Some(acl) = &self.acl {
                // SAFETY: `fd` is open and `acl` an ACL, for the length of the call.
                unsafe { acl_set_fd(fd, acl.0) };
            }
            // Last: a locked file takes no ACL.
            if let Some(flags) = self.flags {
                // SAFETY: `fd` is open for the length of the call.
                unsafe { libc::fchflags(fd, flags) };
            }
        }
    }

    /// The ACL a file had before [`let_be_removed`].
    pub struct Had {
        at: CString,
        acl: Acl,
    }

    impl Had {
        pub fn put_back(self) {
            self.acl.set(&self.at);
        }
    }

    /// Let this user remove or replace the file at `path`, whatever its ACL or its
    /// folder's says. It has the rest of its ACL still, so a spyc killed then takes
    /// nothing from it. `None` when it can't be.
    pub fn let_be_removed(path: &Path) -> Option<Had> {
        let at = c_path(path)?;
        let read = || Acl::of(&at).or_else(Acl::empty);
        let (acl, mut free) = (read()?, read()?);
        (free.allow_removal() && free.set(&at)).then_some(Had { at, acl })
    }

    /// Have the folder `made`, spyc's own, give what is made in it what `folder` gives,
    /// and let it be removed whatever `folder` lets go. Nothing else of `folder`'s ACL
    /// is in force in it.
    pub fn gives_as(folder: &Path, made: &Path) {
        let (Some(folder), Some(made)) = (c_path(folder), c_path(made)) else {
            return;
        };
        let Some(gives) = Acl::of_folder(&folder) else {
            return;
        };
        let Some(mut acl) = Acl::removable().or_else(Acl::empty) else {
            return;
        };
        for entry in gives.entries() {
            if GIVEN_ON.iter().any(|flag| entry.is(*flag))
                && let Some(new) = acl.take(&entry)
            {
                new.make(ONLY_GIVEN_ON);
            }
        }
        acl.set(&made);
    }

    /// What to give back to `made`, a copy of `from` that is to replace `old`, from which
    /// `kept` was taken: with the ACL that `old` would have with `from` copied into it,
    /// `from`'s own entries and those `old` has from its folder. With no `old`, `made`
    /// was there first, and `from` was copied into that.
    pub fn as_if_written_into(
        old: Option<&Path>,
        from: &Path,
        made: &Path,
        kept: Option<Kept>,
    ) -> Option<Kept> {
        let acl = |path: &Path| c_path(path).as_ref().and_then(Acl::of);
        let from = acl(from);
        let has = kept.as_ref().and_then(|kept| kept.acl.as_ref());
        let old = old.map(acl);
        let old = old.as_ref().map_or(has, Option::as_ref);
        if old.is_none() && from.is_none() && has.is_none() {
            return kept;
        }
        let Some(mut acl) = Acl::empty() else {
            return kept;
        };
        for (of, inherited) in [(from.as_ref(), false), (old, true)] {
            for entry in of.into_iter().flat_map(Acl::entries) {
                if entry.is(INHERITED) == inherited {
                    acl.take(&entry);
                }
            }
        }
        let (file, flags) = match kept {
            Some(kept) => (kept.file, kept.flags),
            None => (itself(made)?, None),
        };
        Some(Kept {
            file,
            flags,
            acl: Some(acl),
        })
    }

    /// Have `to`, where nothing is, share the blocks of the file `from`, as
    /// `std::fs::copy` tries first. An error on a disk that can't, and between two.
    pub fn clone(from: &Path, to: &Path) -> io::Result<()> {
        let from = File::open(from)?;
        let to = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: `from` is open and `to` a C string, for the length of the call.
        if unsafe { libc::fclonefileat(from.as_raw_fd(), libc::AT_FDCWD, to.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// `std::fs::copy` into `to`, a file that is open and stays the same one, and keeps
    /// its ACL, which lets it be removed: [`as_if_written_into`] has the one it gets.
    pub fn copy_into(from: &File, to: &File) -> io::Result<()> {
        to.set_permissions(from.metadata()?.permissions())?;
        let all = libc::COPYFILE_STAT | libc::COPYFILE_XATTR | libc::COPYFILE_DATA;
        let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
        // SAFETY: both are open for the length of the call, which takes no state.
        if unsafe { libc::fcopyfile(from, to, std::ptr::null_mut(), all) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod elsewhere {
    use std::fs::File;
    use std::io;
    use std::path::Path;

    /// Nothing is ever taken off.
    #[expect(clippy::empty_enums, reason = "`!` takes no methods")]
    pub enum Kept {}

    pub const fn let_go(_: &Path, _: Option<Had>) -> Option<Kept> {
        None
    }

    impl Kept {
        pub const fn give_back(self) {
            match self {}
        }

        pub const fn put_back(self) {
            match self {}
        }
    }

    /// Nothing ever keeps one from being removed.
    pub type Had = Kept;

    pub const fn let_be_removed(_: &Path) -> Option<Had> {
        None
    }

    pub const fn gives_as(_: &Path, _: &Path) {}

    /// Give `made`, a copy of `from` that is to replace `old`, the attributes that `old`
    /// would have with `from` copied into it: all it has but its capabilities, its ACL
    /// among them.
    pub fn as_if_written_into(
        old: Option<&Path>,
        _from: &Path,
        made: &Path,
        _: Option<Kept>,
    ) -> Option<Kept> {
        let old = old?;
        use rustix::fs::{XattrFlags, removexattr, setxattr};
        // Of the system's own, only the ones a file is found or shared by.
        let stays = |name: &[u8]| {
            let system: [&[u8]; 2] = [ACL, b"security.selinux"];
            name.starts_with(b"user.") || system.contains(&name)
        };
        let had = attributes(old);
        let given = attributes(made);
        if had.is_empty() && given.is_empty() {
            return None;
        }
        let there = std::fs::metadata(made).ok()?;
        // A copy of a read-only file takes no attribute from its owner either.
        let writable = std::os::unix::fs::PermissionsExt::from_mode(0o600);
        let _ = std::fs::set_permissions(made, writable);
        if !had.iter().any(|name| name == ACL) && given.iter().any(|name| name == ACL) {
            let _ = removexattr(made, ACL);
        }
        for name in had.iter().filter(|name| stays(name)) {
            if let Some(value) = attribute(old, name) {
                let _ = setxattr(made, name.as_slice(), &value, XattrFlags::empty());
            }
        }
        // An ACL brings a mode of its own.
        let _ = std::fs::set_permissions(made, there.permissions());
        None
    }

    const ACL: &[u8] = b"system.posix_acl_access";

    /// The names of the attributes the file at `path` has.
    fn attributes(path: &Path) -> Vec<Vec<u8>> {
        use rustix::fs::{listxattr, listxattr_query};
        let mut names = vec![0; listxattr_query(path).unwrap_or(0)];
        let len = match names.len() {
            0 => 0,
            _ => listxattr(path, names.as_mut_slice()).unwrap_or(0),
        };
        let names = names[..len].split(|byte| *byte == 0);
        let names = names.filter(|name| !name.is_empty());
        names.map(<[u8]>::to_vec).collect()
    }

    fn attribute(path: &Path, name: &[u8]) -> Option<Vec<u8>> {
        use rustix::fs::{getxattr, getxattr_query};
        let mut value = vec![0; getxattr_query(path, name).ok()?];
        let len = match value.len() {
            0 => 0,
            _ => getxattr(path, name, value.as_mut_slice()).ok()?,
        };
        value.truncate(len);
        Some(value)
    }

    /// `std::fs::copy` does no more than [`copy_into`] here.
    pub fn clone(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// `std::fs::copy` into `to`, a file that is open and stays the same one.
    pub fn copy_into(mut from: &File, mut to: &File) -> io::Result<()> {
        io::copy(&mut from, &mut to)?;
        to.set_permissions(from.metadata()?.permissions())
    }
}
