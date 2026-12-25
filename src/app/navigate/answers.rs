//! Answering an agent that asked for a folder, once it has opened or failed
//! (#60). The loop never waits for either: the answer is kept here with the
//! number of the opening it is about. One that ends any other way (given up,
//! replaced, or its project closed) is answered by [`App::settle_folder_answers`].

use std::sync::mpsc::Sender;

use crate::app::App;
use crate::app::state::folder::{After, Seek, Want};
use crate::app::state::{ProjectId, Side};
use crate::mcp_cmd::McpResponse;

/// What an agent asked for.
#[derive(Clone, Copy)]
pub(in crate::app) enum Asked {
    Navigate,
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

    /// Answer with the end of the opening just begun.
    fn answer_once_open(&mut self, asked: Asked, reply: Sender<McpResponse>) {
        self.runtime.folder_answers.push(FolderAnswer {
            project: self.state.active,
            number: self.state.folders.asked,
            asked,
            reply,
        });
    }

    /// Say where a navigation led, and write the context: an agent commonly
    /// reads it right after, and the debounced write can lag seconds behind
    /// under a burst of typing.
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
        let response = match (asked, landed) {
            (Asked::Navigate, Ok(())) => McpResponse::Ok {
                message: serde_json::to_string_pretty(&self.snapshot_context()).unwrap_or_default(),
            },
            (Asked::Navigate, Err(why)) => McpResponse::Error {
                message: format!("navigate failed: {why}"),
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
            let _ = answer.reply.send(McpResponse::Error {
                message: "the folder was not opened: the user gave it up, or the column was \
                          sent elsewhere meanwhile"
                    .into(),
            });
        }
    }
}
