//! A listed file's change time and owner, which the jar sweep's listing
//! keys each saved session on (`state::sessions::jar_sockets_named_in`,
//! #1934).

impl super::Listed {
    /// When its inode last changed: a write, a rename, a new link or mode.
    /// A file saved in its place has its own, even at the same inode.
    pub fn changed(&self) -> std::time::SystemTime {
        let secs = u64::try_from(i128::from(self.stat.st_ctime)).unwrap_or(0);
        let nanos = u64::try_from(i128::from(self.stat.st_ctime_nsec)).unwrap_or(0);
        std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(secs)
            + std::time::Duration::from_nanos(nanos)
    }

    /// Whether it is this user's own, as every file spyc reads here must be.
    pub fn is_own(&self) -> bool {
        self.stat.st_uid == super::this_uid()
    }
}
