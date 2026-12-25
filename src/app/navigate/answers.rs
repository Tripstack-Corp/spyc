//! Answering an agent that asked for a folder, once it has opened or failed
//! (#60). The loop never waits for either: the answer is kept here with the
//! number of the opening it is about. One that ends any other way (given up,
//! replaced, or its project closed) is answered by [`App::settle_folder_answers`].

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use crate::app::App;
use crate::app::state::folder::{After, Seek, Want};
use crate::app::state::{ProjectId, Side};
use crate::mcp_cmd::McpResponse;

/// What an agent asked for.
pub(in crate::app) enum Asked {
    Navigate,
    /// `open_worktree`, at this folder.
    ColumnB(PathBuf),
    /// `create_worktree open=true`: the tree is there whether or not `b` opens,
    /// so this is the answer.
    Created(McpResponse),
}

/// An answer that waits for a folder.
pub(in crate::app) struct FolderAnswer {
    project: ProjectId,
    /// The opening's.
    number: u64,
    asked: Asked,
    reply: Sender<McpResponse>,
}

impl App {
    /// `navigate_to`, from an agent.
    pub(in crate::app) fn navigate_for(&mut self, path: &str, reply: Sender<McpResponse>) {
        self.navigate(path, "[mcp] navigate failed");
        self.answer_once_open(Asked::Navigate, reply);
    }

    /// Go to `path`, a folder or a file in one, for an agent or a script.
    pub(in crate::app) fn navigate(&mut self, path: &str, err_prefix: &'static str) {
        self.open_folder(Want {
            after: After::Navigated,
            ..Want::new(crate::paths::expand(path), Seek::LeadsTo, err_prefix)
        });
    }

    /// Answer with the end of the opening just begun. In a mounted archive it
    /// has ended already.
    pub(in crate::app) fn answer_once_open(&mut self, asked: Asked, reply: Sender<McpResponse>) {
        let (project, number) = (self.state.active, self.state.folders.asked);
        self.runtime.folder_answers.push(FolderAnswer {
            project,
            number,
            asked,
            reply,
        });
        if !self.state.is_opening(project, number) {
            self.answer_folder(number, Ok(()));
        }
    }

    /// Say where a navigation led. A script's isn't answered, so its context
    /// is written here.
    pub(super) fn say_navigated(&mut self, side: Side) {
        let dir = self.state.col(side).listing.dir.display().to_string();
        self.state.flash_info(format!("[mcp] navigated to {dir}"));
        self.write_context();
    }

    /// The opening `number` has landed or failed.
    pub(super) fn answer_folder(&mut self, number: u64, landed: Result<(), String>) {
        let answers = &mut self.runtime.folder_answers;
        let Some(at) = answers.iter().position(|a| a.number == number) else {
            return;
        };
        let FolderAnswer { asked, reply, .. } = answers.remove(at);
        // An agent commonly reads the context right after, and the debounced
        // write can lag seconds behind under a burst of typing.
        self.write_context();
        let ok = |message| McpResponse::Ok { message };
        let response = match (asked, landed) {
            (Asked::Created(response), _) => response,
            (Asked::Navigate, Ok(())) => {
                ok(serde_json::to_string_pretty(&self.snapshot_context()).unwrap_or_default())
            }
            (Asked::ColumnB(_), Ok(())) => {
                let dir = &self.state.col(Side::Right).listing.dir;
                ok(format!("opened column b at {}", dir.display()))
            }
            (Asked::Navigate, Err(why)) => McpResponse::Error {
                message: format!("navigate failed: {why}"),
            },
            (Asked::ColumnB(dir), Err(why)) => McpResponse::Error {
                message: format!("open {}: {why}", dir.display()),
            },
        };
        // An agent that has stopped waiting took its end of this away.
        let _ = reply.send(response);
    }

    /// Answer those whose folder won't land now. Nothing wakes the loop for
    /// them: what ended the opening did.
    pub(in crate::app) fn settle_folder_answers(&mut self) {
        if self.runtime.folder_answers.is_empty() {
            return;
        }
        let answers = std::mem::take(&mut self.runtime.folder_answers);
        let (waiting, ended) = answers
            .into_iter()
            .partition(|a| self.state.is_opening(a.project, a.number));
        self.runtime.folder_answers = waiting;
        let ended: Vec<FolderAnswer> = ended;
        for answer in ended {
            let response = match answer.asked {
                Asked::Created(response) => response,
                Asked::Navigate | Asked::ColumnB(_) => McpResponse::Error {
                    message: "the folder was not opened: the user gave it up, or the column \
                              was sent elsewhere meanwhile"
                        .into(),
                },
            };
            let _ = answer.reply.send(response);
        }
    }
}
