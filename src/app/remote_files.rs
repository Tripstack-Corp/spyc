//! A remote tab's paths and files (#2182). Its program prints the
//! far host's paths, so `gf`, `gF` and `J` find theirs with one batched
//! `stat` there and `gf`/`gF` open it as a read-only view fetched through
//! the host's connection, titled `host:path` and marked remote; `^a s`
//! copies the picks into the far user's `~/.cache/spyc/xfer/<id>/` and
//! types the far paths. A host's `map` (`[remote.hosts.<name>]`) turns a far
//! path into the local checkout's, and a local pick into its far path, so
//! nothing is fetched or copied for those. Each ssh round trip runs on a
//! worker and lands on [`RemoteFiles::landed`]. A far directory opens in a
//! file column ([`column`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};

use super::{App, Effect, Wake};
use crate::app::effect::{PaneInput, PaneTarget};
use crate::app::inventory_ops::{InventoryOp, YankSource};
use crate::pane::jar::remote::files::{self, FarFiles, Found, Hosts, Kind, PathMap};
use crate::pane::pathref::PathRef;
use crate::ui::pager::{PagerView, RemoteSource, StagedCopy};

mod column;

/// The most of a far file a view fetches.
pub(super) const VIEW_LIMIT: usize = 4 * 1024 * 1024;

/// A project's remote-file work: the hosts it reaches and what landed.
#[derive(Default)]
pub(super) struct RemoteFiles {
    /// The connected hosts; `None` is spyc's own ([`files::Connected`]).
    pub(super) hosts: Option<Arc<dyn Hosts>>,
    pub(super) landed: super::landing::Landing<Landed>,
    /// The newest look's number: an older one landing late is dropped.
    seq: u64,
    /// The newest far listing's number, as [`Self::seq`].
    column_seq: u64,
}

/// What `gf`, `gF` or `J` asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sink {
    Goto { open_at_line: bool },
    Jump,
}

/// A far file read for a view.
#[derive(Debug)]
pub(super) struct Fetched {
    pub(super) path: String,
    pub(super) line: Option<usize>,
    pub(super) bytes: Vec<u8>,
    /// Whether the file goes on past [`VIEW_LIMIT`].
    pub(super) more: bool,
    /// The whole file's local copy, for `yy`.
    pub(super) copy: Option<StagedCopy>,
}

/// What a look found.
#[derive(Debug)]
pub(super) enum Looked {
    Local(PathRef),
    View(Fetched),
    /// A far directory: shown in a column.
    Dir(String),
    /// A far non-file that isn't a directory: named, never opened.
    NotAFile(String),
    /// What `J` offers: nothing read.
    Named(String),
}

/// A worker's answer.
#[derive(Debug)]
pub(super) enum Landed {
    Looked {
        seq: u64,
        host: String,
        sink: Sink,
        outcome: anyhow::Result<Option<Looked>>,
    },
    Sent {
        host: String,
        outcome: anyhow::Result<String>,
    },
    Column(column::Listed),
}

/// What `gf`/`gF`/`J` found in a remote tab's `lines`, its cwd there `cwd`,
/// read for a view when `sink` opens one.
pub(super) fn look(
    far: Option<&dyn FarFiles>,
    map: &PathMap,
    lines: &[String],
    cwd: &str,
    sink: Sink,
) -> anyhow::Result<Option<Looked>> {
    let Some(found) = files::find(far, map, lines, cwd)? else {
        return Ok(None);
    };
    let (path, line, kind) = match found {
        Found::Local(r) => return Ok(Some(Looked::Local(r))),
        Found::Far { path, line, kind } => (path, line, kind),
    };
    if sink == Sink::Jump {
        return Ok(Some(Looked::Named(path)));
    }
    if kind == Kind::Dir {
        return Ok(Some(Looked::Dir(path)));
    }
    if kind != Kind::File {
        return Ok(Some(Looked::NotAFile(path)));
    }
    let far = far.ok_or_else(|| anyhow::anyhow!("no connection to read {path}"))?;
    let (bytes, more) = far.read(&path, VIEW_LIMIT)?;
    let copy = if more {
        None
    } else {
        Some(staged(&path, &bytes)?)
    };
    Ok(Some(Looked::View(Fetched {
        path,
        line,
        bytes,
        more,
        copy,
    })))
}

/// `bytes` of far `path` in a private local directory, under the path's
/// own file name, so the inventory names the copy as the file.
fn staged(path: &str, bytes: &[u8]) -> anyhow::Result<StagedCopy> {
    use anyhow::Context as _;
    let dir = tempfile::Builder::new()
        .prefix("spyc-remote-")
        .tempdir()
        .context("a directory for the far file's copy")?;
    let name = Path::new(path)
        .file_name()
        .map_or_else(|| "file".into(), std::ffi::OsStr::to_os_string);
    let file = dir.path().join(name);
    crate::state::private::write(&file, bytes)
        .with_context(|| format!("write {}", file.display()))?;
    Ok(StagedCopy { _dir: dir, file })
}

/// `J`'s `host:path` opened: `path` asked of `far` and read for a view.
pub(super) fn open_far(far: Option<&dyn FarFiles>, path: &str) -> anyhow::Result<Option<Looked>> {
    let far = far.ok_or_else(|| anyhow::anyhow!("no connection to read {path}"))?;
    let kind = far
        .stat(&[files::word(path)?])?
        .first()
        .copied()
        .unwrap_or(Kind::Missing);
    match kind {
        Kind::Missing => anyhow::bail!("{path} isn't there"),
        Kind::Dir => Ok(Some(Looked::Dir(path.to_string()))),
        Kind::Other => Ok(Some(Looked::NotAFile(path.to_string()))),
        Kind::File => {
            let (bytes, more) = far.read(path, VIEW_LIMIT)?;
            let copy = if more {
                None
            } else {
                Some(staged(path, &bytes)?)
            };
            Ok(Some(Looked::View(Fetched {
                path: path.to_string(),
                line: None,
                bytes,
                more,
                copy,
            })))
        }
    }
}

/// How `^a P` and `^a i` label a file for a remote tab's program: its far
/// path through the host's map, else `host:path` naming this machine,
/// `here`. A label already naming a host (an inventory copy taken from a
/// remote view) is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeLabels {
    pub(super) here: String,
    pub(super) map: PathMap,
}

impl PipeLabels {
    pub(super) fn label(&self, path: &Path) -> String {
        let shown = path.display().to_string();
        if !path.is_absolute() {
            return shown;
        }
        self.map
            .to_remote(path)
            .unwrap_or_else(|| files::host_path(&self.here, &shown))
    }
}

/// This machine's name, as `^a P` labels a local file for a remote tab.
fn this_host() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

/// The text `^a s` types for `picks` in a remote tab: each pick's far
/// path, a mapped one translated, any other copied through `far` into
/// transfer directory `id`, each followed by a space.
pub(super) fn send(
    far: Option<&dyn FarFiles>,
    map: &PathMap,
    picks: &[crate::shell::PanePath],
    id: &str,
) -> anyhow::Result<String> {
    let mut typed = String::new();
    for pick in picks {
        let far_path = if let Some(mapped) = map.to_remote(&pick.path) {
            mapped
        } else {
            anyhow::ensure!(
                !pick.is_dir,
                "{} is a directory: spyc copies only files to another host",
                pick.path.display()
            );
            let name = pick
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| anyhow::anyhow!("{} has no file name", pick.path.display()))?;
            let far = far.ok_or_else(|| anyhow::anyhow!("no connection to copy to"))?;
            far.put(&pick.path, id, name)?
        };
        typed.push_str(files::word(&far_path)?);
        typed.push(' ');
    }
    Ok(typed)
}

impl App {
    /// The active tab's host and its program's cwd there, for a remote tab:
    /// the cwd its jar last said (J3), else the one it started in.
    pub(super) fn active_remote(&self) -> Option<(String, String)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let host = tabs.active().host.remote_jar()?.host.clone();
        let cwd = tabs
            .tabs()
            .get(tabs.active_index())
            .and_then(|t| t.remote_facts())
            .and_then(|f| f.cwd.clone())
            .unwrap_or_else(|| tabs.active_info().cwd.to_string_lossy().into_owned());
        Some((host, cwd))
    }

    /// `host`'s `map`, from the config.
    pub(super) fn path_map(&self, host: &str) -> PathMap {
        let maps = &self.state.active_project().config.remote.maps;
        maps.get(host).cloned().unwrap_or_default()
    }

    /// How `^a P` and `^a i` label files for the active tab: `None` for a
    /// local tab.
    pub(super) fn pipe_labels(&self) -> Option<Box<PipeLabels>> {
        let (host, _) = self.active_remote()?;
        Some(Box::new(PipeLabels {
            here: this_host(),
            map: self.path_map(&host),
        }))
    }

    fn far_files(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        let hosts = self.runtime.project().remote_files.hosts.as_deref();
        hosts.unwrap_or(&files::Connected).files(host)
    }

    /// `gf`, `gF` or `J` in a remote tab: looked up on a worker. Returns
    /// whether the active tab is remote (and so whether this took it).
    pub(super) fn remote_pane_text(&mut self, lines: &[String], sink: Sink) -> bool {
        let Some((host, cwd)) = self.active_remote() else {
            return false;
        };
        let far = self.far_files(&host);
        let map = self.path_map(&host);
        let results = self
            .runtime
            .project()
            .remote_files
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::RemoteFiles);
        let remote = &mut self.runtime.project_mut().remote_files;
        remote.seq += 1;
        let seq = remote.seq;
        let lines = lines.to_vec();
        let stopped_host = host.clone();
        super::landing::spawn_worker(
            results,
            move || Landed::Looked {
                seq,
                outcome: look(far.as_deref(), &map, &lines, &cwd, sink),
                host,
                sink,
            },
            move |why| Landed::Looked {
                seq,
                host: stopped_host,
                sink,
                outcome: Err(anyhow::anyhow!("{why}")),
            },
        );
        true
    }

    /// `J`'s `host:path`, `host` the active remote tab's or one with a
    /// connection: opened as a remote view on a worker. Returns whether
    /// `text` named one (and so whether this took it).
    pub(super) fn jump_to_far(&mut self, text: &str) -> bool {
        let Some((host, path)) = text.split_once(':') else {
            return false;
        };
        let active = self.active_remote().map(|(host, _)| host);
        if !path.starts_with('/')
            || (active.as_deref() != Some(host) && self.far_files(host).is_none())
        {
            return false;
        }
        let (host, path) = (host.to_string(), path.to_string());
        let far = self.far_files(&host);
        let results = self
            .runtime
            .project()
            .remote_files
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::RemoteFiles);
        let remote = &mut self.runtime.project_mut().remote_files;
        remote.seq += 1;
        let seq = remote.seq;
        let stopped_host = host.clone();
        let sink = Sink::Goto {
            open_at_line: false,
        };
        super::landing::spawn_worker(
            results,
            move || Landed::Looked {
                seq,
                outcome: open_far(far.as_deref(), &path),
                host,
                sink,
            },
            move |why| Landed::Looked {
                seq,
                host: stopped_host,
                sink,
                outcome: Err(anyhow::anyhow!("{why}")),
            },
        );
        true
    }

    /// `^a s` in a remote tab: the picks copied there (or mapped) on a
    /// worker, then their far paths typed. `None` for a local tab.
    pub(super) fn send_picks_to_remote(
        &mut self,
        picks: Vec<crate::shell::PanePath>,
    ) -> Option<Vec<Effect>> {
        let (host, _) = self.active_remote()?;
        // Picks in a column on this tab's host are typed as their far paths.
        let mut typed = String::new();
        let mut here = Vec::with_capacity(picks.len());
        for pick in picks {
            match crate::app::state::remote_dir::parse(&pick.path) {
                Some((h, p)) if h == host => match files::word(&p) {
                    Ok(w) => {
                        typed.push_str(w);
                        typed.push(' ');
                    }
                    Err(e) => {
                        self.state.flash_error(format!("{host}: {e:#}"));
                        return Some(Vec::new());
                    }
                },
                Some((h, p)) => {
                    self.state.flash_error(format!(
                        "{} is on {h}, and this tab runs on {host}",
                        files::host_path(&h, &p)
                    ));
                    return Some(Vec::new());
                }
                None => here.push(pick),
            }
        }
        let picks = here;
        if picks.is_empty() {
            return Some(vec![Effect::SendToPane {
                target: PaneTarget::Active,
                input: PaneInput::Bytes(typed.into_bytes()),
                on_ok: Some(format!("sent to {host}")),
                err_prefix: Some("send failed"),
            }]);
        }
        let far = self.far_files(&host);
        let map = self.path_map(&host);
        let results = self
            .runtime
            .project()
            .remote_files
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::RemoteFiles);
        let id = transfer_id();
        self.state
            .flash_info(format!("copying {} file(s) to {host}…", picks.len()));
        let stopped_host = host.clone();
        super::landing::spawn_worker(
            results,
            move || Landed::Sent {
                outcome: send(far.as_deref(), &map, &picks, &id).map(|sent| typed + &sent),
                host,
            },
            move |why| Landed::Sent {
                host: stopped_host,
                outcome: Err(anyhow::anyhow!("{why}")),
            },
        );
        Some(Vec::new())
    }

    /// Take what the workers landed. Returns whether the frame changed and
    /// the effects to run.
    pub(crate) fn apply_remote_files(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.project_mut().remote_files.landed.drain();
        let latest = self.runtime.project().remote_files.seq;
        let mut draw = false;
        let mut effects = Vec::new();
        for one in landed {
            match one {
                Landed::Looked { seq, .. } if seq != latest => {}
                Landed::Looked {
                    host,
                    sink,
                    outcome,
                    ..
                } => {
                    draw = true;
                    self.land_look(&host, sink, outcome);
                }
                Landed::Column(listed) => {
                    draw = true;
                    self.land_far_listing(listed);
                }
                Landed::Sent { host, outcome } => {
                    draw = true;
                    match outcome {
                        Ok(typed) => effects.push(Effect::SendToPane {
                            target: PaneTarget::Active,
                            input: PaneInput::Bytes(typed.into_bytes()),
                            on_ok: Some(format!("sent to {host}")),
                            err_prefix: Some("send failed"),
                        }),
                        Err(e) => self.state.flash_error(format!("{host}: {e:#}")),
                    }
                }
            }
        }
        (draw, effects)
    }

    fn land_look(&mut self, host: &str, sink: Sink, outcome: anyhow::Result<Option<Looked>>) {
        let looked = match outcome {
            Ok(Some(looked)) => looked,
            Ok(None) => {
                if matches!(sink, Sink::Goto { .. }) {
                    self.state
                        .flash_error("no path reference found in pane output");
                }
                return;
            }
            Err(e) => {
                self.state.flash_error(format!("{host}: {e:#}"));
                return;
            }
        };
        match (sink, looked) {
            (Sink::Jump, Looked::Local(r)) => {
                self.offer_jump(crate::paths::display_tilde(&r.path));
            }
            (Sink::Jump, Looked::Named(p) | Looked::NotAFile(p) | Looked::Dir(p)) => {
                self.offer_jump(files::host_path(host, &p));
            }
            (Sink::Jump, Looked::View(f)) => self.offer_jump(files::host_path(host, &f.path)),
            (Sink::Goto { open_at_line }, Looked::Local(r)) => {
                self.navigate_to_ref(r, open_at_line);
            }
            (Sink::Goto { .. }, Looked::NotAFile(p) | Looked::Named(p)) => {
                self.state.flash_error(format!(
                    "{} isn't a file: spyc opens only another host's files",
                    files::host_path(host, &p)
                ));
            }
            (Sink::Goto { .. }, Looked::View(f)) => self.open_remote_view(host, f),
            (Sink::Goto { .. }, Looked::Dir(p)) => self.open_remote_column(host, &p),
        }
    }

    fn offer_jump(&mut self, path: String) {
        if let super::Mode::Prompting(p) = &mut self.state.mode
            && matches!(p.kind, super::PromptKind::Jump)
        {
            p.suggestion = Some(path);
        }
    }

    /// Show a far file read-only, titled `host:path` and marked remote.
    pub(super) fn open_remote_view(&mut self, host: &str, f: Fetched) {
        let shown = files::host_path(host, &f.path);
        let mut title = format!("{shown}  (remote, read-only)");
        if f.more {
            title = format!("{title}  first {} MiB", VIEW_LIMIT / (1024 * 1024));
        }
        let mut view = PagerView::new_styled(title, super::util::buffer_to_lines(&f.bytes));
        view.remote = Some(RemoteSource {
            host: host.to_string(),
            path: f.path,
            copy: f.copy.map(Arc::new),
            pending_y: false,
        });
        if let Some(line) = f.line {
            view.scroll = line.saturating_sub(1);
        }
        self.set_pager(view);
        self.state.active_project_mut().focus = super::state::Focus::FileList;
        self.view.needs_full_repaint = true;
    }

    /// A key in a remote view: `v` is refused (the view is read-only); `y`
    /// waits for a second key: `y` takes a copy into the inventory, `f` copies
    /// `host:path` and `d` its directory as `host:dir`. `None` passes the key
    /// on.
    pub(super) fn remote_view_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        // `open_remote_view` sets the top pager, so only that slot holds one.
        let in_view = self.active_pager_ref()?;
        if in_view.remote.is_none() || !std::ptr::eq(in_view, self.view.project().pager.as_ref()?) {
            return None;
        }
        let view = self.view.project_mut().pager.as_mut()?;
        let remote = view.remote.as_mut()?;
        if std::mem::take(&mut remote.pending_y) {
            let remote = remote.clone();
            return Some(match key.code {
                KeyCode::Char('y') => self.take_remote_copy(&remote),
                KeyCode::Char('f') => copy_text(files::host_path(&remote.host, &remote.path)),
                KeyCode::Char('d') => {
                    let dir = Path::new(&remote.path)
                        .parent()
                        .map_or_else(|| "/".to_string(), |d| d.display().to_string());
                    copy_text(files::host_path(&remote.host, &dir))
                }
                _ => Vec::new(),
            });
        }
        match key.code {
            KeyCode::Char('y') if key.modifiers.is_empty() => {
                remote.pending_y = true;
                Some(Vec::new())
            }
            KeyCode::Char('v') if key.modifiers.is_empty() => {
                let shown = files::host_path(&remote.host, &remote.path);
                self.state
                    .flash_error(format!("{shown} is another host's file, read-only here"));
                Some(Vec::new())
            }
            _ => None,
        }
    }

    fn take_remote_copy(&mut self, remote: &RemoteSource) -> Vec<Effect> {
        let shown = files::host_path(&remote.host, &remote.path);
        let Some(copy) = &remote.copy else {
            self.state.flash_error(format!(
                "{shown} is larger than the view, so no copy was taken"
            ));
            return Vec::new();
        };
        vec![Effect::Inventory(InventoryOp::Yank {
            sources: vec![YankSource {
                read: copy.file.clone(),
                record_as: PathBuf::from(shown),
            }],
        })]
    }
}

fn copy_text(text: String) -> Vec<Effect> {
    vec![Effect::CopyToClipboard {
        text,
        ok: crate::app::effect::ClipMsg::SinglePath,
    }]
}

/// A transfer directory's name: 16 hex digits from `/dev/urandom`, or the
/// clock and pid where that can't be read.
fn transfer_id() -> String {
    use std::io::Read as _;
    let mut raw = [0u8; 8];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut raw));
    if read.is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        raw = (nanos as u64 ^ u64::from(std::process::id())).to_be_bytes();
    }
    raw.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
#[path = "remote_files/tests.rs"]
mod tests;
