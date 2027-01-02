//! The images pasted into a remote tab (#2182): the one on its way to the tab's
//! host, and the tab's own directory there for those that came.
//!
//! That directory is in the one that goes with the host's connection
//! (`remote::tools_dir`), so a link that drops takes the images with it, and
//! spyc's end does. It goes before then with the tab, its program or its passing
//! to another pane or spyc, and an image on its way is then given up.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use anyhow::{anyhow, bail};

use super::super::tokens;
use super::{FarTab, Link, ssh};
use crate::remote::images::{Spot, put, remove};

/// The next paste's number.
static PASTES: AtomicU64 = AtomicU64::new(1);

/// How far an image was when it was given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GivenUp {
    /// The clipboard hadn't been read.
    Unread,
    OnItsWay,
}

/// A remote tab's images.
#[derive(Debug, Clone, Default)]
pub(super) struct Images(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    going: Option<Going>,
    dir: Option<Dir>,
}

/// An image being read here or on its way there.
#[derive(Debug)]
struct Going {
    /// Which paste it is, of any into any tab: a program started again in the
    /// tab never takes the last one's for its own.
    number: u64,
    /// Its size, once it has been read here and goes.
    size: Option<u64>,
    /// Its `ssh` ends once nobody holds this.
    wanted: Arc<()>,
}

/// The tab's directory on its host.
#[derive(Debug)]
struct Dir {
    path: String,
    host: String,
    link: Link,
    /// The images there, the oldest first, and the size of each.
    images: Vec<(String, u64)>,
}

/// The most images a tab keeps there, and the most bytes of them: a host often
/// has them in its memory.
const MOST_IMAGES: usize = 20;
const MOST_BYTES: u64 = 100 * 1024 * 1024;

/// How many of `images`, the oldest first, go as one of `size` comes.
fn making_room(images: &[(String, u64)], size: u64) -> usize {
    let mut bytes = size + images.iter().map(|(_, size)| size).sum::<u64>();
    let mut left = images.len() + 1;
    let goes = |(_, size): &&(String, u64)| {
        let goes = left > MOST_IMAGES || bytes > MOST_BYTES;
        left -= 1;
        bytes -= size;
        goes
    };
    images.iter().take_while(goes).count()
}

impl Dir {
    /// Whether it is in `kept`, the directory of the connection there is now.
    fn is_in(&self, kept: &str) -> bool {
        Path::new(&self.path).parent() == Some(Path::new(kept))
    }
}

impl Drop for Dir {
    /// Have it go from the host, off this thread: the loop's may be this one.
    fn drop(&mut self) {
        let machine = ssh::hosts().known_as(&self.host, &self.link.alias);
        // A connection that has gone took it along.
        if !(ssh::hosts().tools_dir_now(&machine)).is_some_and(|kept| self.is_in(&kept)) {
            return;
        }
        let (link, path) = (self.link.clone(), std::mem::take(&mut self.path));
        let _ = std::thread::Builder::new()
            .name("far-images-close".into())
            .spawn(move || remove(&link, &path));
    }
}

impl Images {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Give up what is on its way, and have the directory there go.
    pub(super) fn close(&self) {
        let mut state = self.lock();
        let was = (state.going.take(), state.dir.take());
        drop(state);
        drop(was);
    }

    fn wanted(&self, number: u64) -> Option<Weak<()>> {
        (self.lock().going.as_ref())
            .filter(|going| going.number == number)
            .map(|going| Arc::downgrade(&going.wanted))
    }

    /// The tab's directory in `kept`: the one there is, else a new name for one,
    /// which the script there makes. `None` once paste `number` isn't wanted, so
    /// a tab that closed gets none.
    fn dir_in(&self, kept: &str, number: u64, host: &str, link: &Link) -> anyhow::Result<String> {
        let new = format!("{kept}/i{}", random()?);
        let mut state = self.lock();
        if state.going.as_ref().is_none_or(|g| g.number != number) {
            bail!("given up");
        }
        if let Some(dir) = state.dir.as_ref().filter(|dir| dir.is_in(kept)) {
            return Ok(dir.path.clone());
        }
        let was = state.dir.replace(Dir {
            path: new.clone(),
            host: host.to_string(),
            link: link.clone(),
            images: Vec::new(),
        });
        drop(state);
        drop(was);
        Ok(new)
    }

    fn has_dir(&self, path: &str) -> bool {
        self.lock().dir.as_ref().is_some_and(|dir| dir.path == path)
    }

    /// The images in the directory `path` that go as one of `size` comes.
    fn old_in(&self, path: &str, size: u64) -> Vec<String> {
        let old = |dir: &Dir| {
            let goes = making_room(&dir.images, size);
            let old = dir.images[..goes].iter();
            old.map(|(file, _)| file.clone()).collect()
        };
        (self.lock().dir.as_ref())
            .filter(|dir| dir.path == path)
            .map_or_else(Vec::new, old)
    }

    /// `file`, of `size`, came to the directory `path`, and `old` went from it.
    fn came(&self, path: &str, (file, size): (&str, u64), old: &[String]) {
        let mut state = self.lock();
        if let Some(dir) = state.dir.as_mut().filter(|dir| dir.path == path) {
            dir.images.retain(|(file, _)| !old.contains(file));
            dir.images.push((file.to_string(), size));
        }
    }

    fn went(&self, file: &str) {
        if let Some(dir) = &mut self.lock().dir {
            dir.images.retain(|(other, _)| other != file);
        }
    }
}

/// A name no one can guess: 32 hex digits.
fn random() -> anyhow::Result<String> {
    let mut random = tokens::new()?;
    random.truncate(32);
    Ok(String::from_utf8(random)?)
}

impl FarTab {
    /// An image is to be read here for the tab: its number, or `None` while
    /// another is on its way.
    pub fn image_begins(&self) -> Option<u64> {
        let mut state = self.tools.images.lock();
        if state.going.is_some() {
            return None;
        }
        let number = PASTES.fetch_add(1, Ordering::Relaxed);
        state.going = Some(Going {
            number,
            size: None,
            wanted: Arc::default(),
        });
        drop(state);
        Some(number)
    }

    /// Image `number` was read, and goes there now, `size` bytes of it. Whether
    /// it is still wanted.
    pub fn image_goes(&self, number: u64, size: u64) -> bool {
        (self.tools.images.lock().going.as_mut())
            .filter(|going| going.number == number)
            .map(|going| going.size = Some(size))
            .is_some()
    }

    /// The size of the image on its way there, if one is.
    pub fn image_on_its_way(&self) -> Option<u64> {
        self.tools.images.lock().going.as_ref()?.size
    }

    /// Image `number` is no more on its way, however it went. Whether it was
    /// still wanted.
    pub fn image_landed(&self, number: u64) -> bool {
        let mut state = self.tools.images.lock();
        state.going.take_if(|g| g.number == number).is_some()
    }

    /// Give up the image being read or on its way, if there is one.
    pub fn gives_image_up(&self) -> Option<GivenUp> {
        let going = self.tools.images.lock().going.take()?;
        let sent = going.size.is_some();
        Some(if sent {
            GivenUp::OnItsWay
        } else {
            GivenUp::Unread
        })
    }

    /// Take the image at `path` there, which came and isn't pasted, away. On a
    /// worker.
    pub fn remove_image(&self, path: &str) {
        self.tools.images.went(path);
        if let Some((link, _)) = ssh::hosts().connected(&self.machine()) {
            remove(&link, path);
        }
    }

    /// Whether the image at `path` there, which came, still is: its connection
    /// and the tab's directory are.
    pub fn image_is_there(&self, path: &str) -> bool {
        let Some(kept) = ssh::hosts().tools_dir_now(&self.machine()) else {
            return false;
        };
        (self.tools.images.lock().dir.as_ref())
            .is_some_and(|dir| dir.is_in(&kept) && path.starts_with(&dir.path))
    }

    /// That the user has disconnected the host, if so: no image goes there, and one that
    /// came goes with the connection.
    pub fn disconnected(&self) -> Option<anyhow::Error> {
        let how = anyhow!(":remote connect {} first", self.host);
        (ssh::hosts().is_cut_off(&self.machine())).then(|| how.context("you disconnected it"))
    }

    /// Put `image`, paste `number`, on the tab's host: its path there. On a
    /// worker: it waits for the host for as long as the image is wanted. It
    /// never connects to one that isn't connected.
    ///
    /// Of an error the outermost says why in spyc's words, and what it wraps may
    /// name the host, a path there or what the host said.
    pub fn put_image(&self, number: u64, image: &[u8]) -> anyhow::Result<String> {
        let images = &self.tools.images;
        let (host, hosts, machine) = (&self.host, ssh::hosts(), &self.machine());
        let wanted = images.wanted(number).ok_or_else(|| anyhow!("given up"))?;
        let Some((link, at)) = hosts.connected(machine) else {
            if let Some(why) = self.disconnected() {
                return Err(why);
            }
            bail!("not connected. Press the key again once the tab is back");
        };
        let new = format!("m{}", random()?);
        let kept = hosts
            .tools_dir(machine, &link, &at, &new)
            .map_err(|e| anyhow!("{e}").context("it can't have a directory there"))?;
        let dir = images.dir_in(&kept, number, host, &link)?;
        let (file, size) = (format!("{dir}/{}.png", random()?), image.len() as u64);
        let old = images.old_in(&dir, size);
        let spot = Spot {
            kept: &kept,
            dir: &dir,
            file: &file,
            old: &old,
        };
        let went = put(&link, spot, image, &wanted);
        if went.is_ok() {
            images.came(&dir, (&file, size), &old);
        }
        // The tab closed meanwhile, and the script may have made it since.
        if !images.has_dir(&dir) {
            remove(&link, &dir);
        }
        went.map(|()| file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The oldest go, no more than need to, for the number or for the bytes.
    #[test]
    fn the_oldest_go_past_either_limit() {
        const MIB: u64 = 1024 * 1024;
        let of =
            |sizes: &[u64]| -> Vec<_> { sizes.iter().map(|n| (String::new(), n * MIB)).collect() };
        let cases: [(&[u64], u64, usize); 9] = [
            (&[], 20, 0),
            (&[1; 19], 1, 0),
            (&[1; 20], 1, 1),
            (&[1; 22], 1, 3),
            (&[20; 4], 20, 0),
            (&[20; 5], 20, 1),
            (&[1, 20, 20, 20, 20, 19], 20, 2),
            (&[5, 20, 20, 20, 20], 20, 1),
            (&[1, 1, 20, 20, 20, 20], 20, 2),
        ];
        for (sizes, size, goes) in cases {
            assert_eq!(making_room(&of(sizes), size * MIB), goes, "{sizes:?}");
        }
    }
}
