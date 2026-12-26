//! What keeps a file where it is on macOS, though its folder may be written to: a
//! flag (Finder's Locked, append-only) or an ACL that denies its removal. A copy
//! may have either from the first, from the file it is of or from its folder, and
//! could then be neither renamed into place nor removed. Elsewhere none of this
//! is there to do.

#[cfg(not(target_os = "macos"))]
pub use elsewhere::let_go;
#[cfg(target_os = "macos")]
pub use macos::let_go;

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CString, c_char, c_int, c_uint, c_void};
    use std::fs::File;
    use std::os::fd::AsRawFd as _;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    /// The flags that refuse a rename or a removal.
    const STOPS: c_uint =
        libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND;

    /// `ACL_TYPE_EXTENDED` in `sys/acl.h`, the one kind macOS has.
    const EXTENDED: c_int = 0x100;

    // `sys/acl.h`, which the `libc` crate leaves out. An `acl_t` is a pointer.
    unsafe extern "C" {
        fn acl_get_link_np(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_set_link_np(path: *const c_char, kind: c_int, acl: *mut c_void) -> c_int;
        fn acl_set_fd(fd: c_int, acl: *mut c_void) -> c_int;
        fn acl_init(count: c_int) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> c_int;
    }

    /// An ACL the system allocated.
    struct Acl(*mut c_void);

    impl Acl {
        fn of(path: &CString) -> Option<Self> {
            // SAFETY: `path` is a C string for the length of the call.
            let acl = unsafe { acl_get_link_np(path.as_ptr(), EXTENDED) };
            (!acl.is_null()).then_some(Self(acl))
        }

        fn empty() -> Option<Self> {
            // SAFETY: it takes a number and returns a new ACL, or null.
            let acl = unsafe { acl_init(0) };
            (!acl.is_null()).then_some(Self(acl))
        }
    }

    impl Drop for Acl {
        fn drop(&mut self) {
            // SAFETY: `acl_get_link_np` or `acl_init` made it, and it is freed once.
            unsafe { acl_free(self.0) };
        }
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
    /// given back: it can't be opened.
    pub fn let_go(path: &Path) -> Option<Kept> {
        let flags = std::fs::symlink_metadata(path).ok()?.st_flags();
        let at = CString::new(path.as_os_str().as_bytes()).ok()?;
        let flags = (flags & STOPS != 0).then_some(flags);
        if let Some(flags) = flags {
            // SAFETY: `at` is a C string for the length of the call.
            unsafe { libc::lchflags(at.as_ptr(), flags & !STOPS) };
        }
        let acl = Acl::of(&at);
        if let Some(none) = acl.as_ref().and_then(|_| Acl::empty()) {
            // SAFETY: `at` is a C string and `none` an ACL, for the length of the call.
            unsafe { acl_set_link_np(at.as_ptr(), EXTENDED, none.0) };
        }
        if flags.is_none() && acl.is_none() {
            return None;
        }
        let file = File::open(path).ok()?;
        Some(Kept { file, flags, acl })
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
}

#[cfg(not(target_os = "macos"))]
mod elsewhere {
    /// Nothing is ever taken off.
    #[expect(clippy::empty_enums, reason = "`!` takes no methods")]
    pub enum Kept {}

    pub const fn let_go(_: &std::path::Path) -> Option<Kept> {
        None
    }

    impl Kept {
        pub const fn give_back(self) {
            match self {}
        }
    }
}
