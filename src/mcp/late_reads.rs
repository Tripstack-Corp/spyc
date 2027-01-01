//! The reads that outlast their call. A read of a disk that doesn't answer
//! can't be cancelled, so its thread stays: a tool keeps [`AT_MOST`] of them at
//! one root, and its next call there is told so at once. Other roots and other
//! tools are read all the same.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// How many reads that outlast their call one tool may keep at one root.
const AT_MOST: usize = 4;

/// By tool and root, how many reads whose call has ended still run.
static LATE: Mutex<BTreeMap<At, usize>> = Mutex::new(BTreeMap::new());

/// The tool and the root of a read.
type At = (String, PathBuf);

/// Which of a call and its read have ended.
#[derive(Default)]
struct Ends {
    call: bool,
    read: bool,
}

/// One read of a root, held by its thread until it ends.
pub(super) struct Read {
    at: At,
    ends: Arc<Mutex<Ends>>,
}

/// The same read, as its call holds it.
pub(super) struct Call {
    at: At,
    ends: Arc<Mutex<Ends>>,
}

/// A read of `root` for `tool`, or why there is none: too many still run.
pub(super) fn begin(tool: &str, root: &Path) -> Result<(Call, Read), String> {
    let at = (tool.to_owned(), root.to_path_buf());
    let late = (LATE.lock().unwrap_or_else(PoisonError::into_inner))
        .get(&at)
        .copied();
    if late.is_some_and(|late| late >= AT_MOST) {
        return Err(format!(
            "{tool} not run: {AT_MOST} earlier calls still wait for {}. Try again once it answers",
            root.display()
        ));
    }
    let ends = Arc::<Mutex<Ends>>::default();
    let call = Call {
        at: at.clone(),
        ends: ends.clone(),
    };
    Ok((call, Read { at, ends }))
}

impl Call {
    /// The call ends without its read, which counts from here to its end.
    pub(super) fn gave_up(self) {
        let mut ends = self.ends.lock().unwrap_or_else(PoisonError::into_inner);
        ends.call = true;
        if !ends.read {
            let mut late = LATE.lock().unwrap_or_else(PoisonError::into_inner);
            *late.entry(self.at).or_default() += 1;
        }
    }
}

impl Drop for Read {
    fn drop(&mut self) {
        let mut ends = self.ends.lock().unwrap_or_else(PoisonError::into_inner);
        ends.read = true;
        // One that has ended has counted this read before it let `ends` go.
        let counted = ends.call;
        drop(ends);
        if !counted {
            return;
        }
        let mut late = LATE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = late.get_mut(&self.at) {
            *count -= 1;
            if *count == 0 {
                late.remove(&self.at);
            }
        }
    }
}
