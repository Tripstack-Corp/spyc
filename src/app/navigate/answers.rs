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
    /// A worktree call, which has done its work whatever comes of the columns,
    /// so this is the answer.
    Worktree(McpResponse),
}

/// An answer that waits for a folder.
pub(in crate::app) struct FolderAnswer {
    project: ProjectId,
    /// The opening's, or none to wait until no column of the project may yet be
    /// sent home.
    number: Option<u64>,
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
            number: Some(number),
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
        let Some(at) = answers.iter().position(|a| a.number == Some(number)) else {
            return;
        };
        let FolderAnswer { asked, reply, .. } = answers.remove(at);
        // An agent commonly reads the context right after, and the debounced
        // write can lag seconds behind under a burst of typing.
        self.write_context();
        let ok = |message| McpResponse::Ok { message };
        let response = match (asked, landed) {
            (Asked::Worktree(response), _) => response,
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

    /// Answer once a column left in a removed tree has been sent home.
    pub(in crate::app) fn answer_once_home(
        &mut self,
        response: McpResponse,
        reply: Sender<McpResponse>,
    ) {
        self.runtime.folder_answers.push(FolderAnswer {
            project: self.state.active,
            number: None,
            asked: Asked::Worktree(response),
            reply,
        });
    }

    /// Answer those whose folder won't land now, or whose columns are home.
    /// Nothing wakes the loop for them: what ended the opening did.
    pub(in crate::app) fn settle_folder_answers(&mut self) {
        if self.runtime.folder_answers.is_empty() {
            return;
        }
        let answers = std::mem::take(&mut self.runtime.folder_answers);
        let (waiting, ended): (Vec<_>, Vec<_>) =
            answers.into_iter().partition(|answer| match answer.number {
                Some(number) => self.state.is_opening(answer.project, number),
                None => self.may_be_sent_home(answer.project),
            });
        self.runtime.folder_answers = waiting;
        for answer in ended {
            if self.state.has_project(answer.project) {
                self.in_project(answer.project, Self::write_context);
            }
            let response = match answer.asked {
                Asked::Worktree(response) => response,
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
