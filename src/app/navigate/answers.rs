//! Answering an agent that asked for a folder, once it has opened or failed
//! (#60). The loop never waits for either: the answer is kept here with what it
//! waits for. An opening that ends any other way (given up, replaced, or its
//! project closed) is answered by [`App::settle_folder_answers`].

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use crate::app::App;
use crate::app::state::Side;
use crate::app::state::folder::{After, Seek, Want};
use crate::mcp_cmd::McpResponse;
use crate::remote::far_path;

/// What an agent asked for.
pub(in crate::app) enum Asked {
    Navigate,
    /// `open_worktree`, at this folder.
    ColumnB(PathBuf),
    /// A worktree call, which has done its work whatever comes of the columns,
    /// so this is the answer.
    Worktree(McpResponse),
}

/// What an answer waits for.
enum Until {
    /// The opening of this number.
    Opened(u64),
    /// Each column in this folder, which has been removed, to be home.
    Home(PathBuf),
}

/// An answer that waits, in its agent's project.
pub(in crate::app) struct FolderAnswer {
    until: Until,
    asked: Asked,
    reply: Sender<McpResponse>,
}

impl FolderAnswer {
    /// What it waited for won't come now.
    pub(in crate::app) fn end(self) {
        let response = match self.asked {
            Asked::Worktree(response) => response,
            Asked::Navigate | Asked::ColumnB(_) => McpResponse::Error {
                message: "the folder was not opened: the user gave it up, or the column was sent \
                          elsewhere meanwhile"
                    .into(),
            },
        };
        // An agent that has stopped waiting took its end of this away.
        let _ = self.reply.send(response);
    }
}

/// `path`, a folder or a file in one, as an agent or a script asks for it.
fn navigation(path: &str, err_prefix: &'static str) -> Want {
    Want {
        after: After::Navigated,
        ..Want::new(crate::paths::expand(path), Seek::LeadsTo, err_prefix)
    }
}

impl App {
    /// `navigate_to`, from an agent. Refused while the user opens a folder
    /// there.
    pub(in crate::app) fn navigate_for(&mut self, path: &str, reply: Sender<McpResponse>) {
        let side = self.agents_column();
        if let Some(refused) = self.no_agents_folder_in(std::iter::once(side)) {
            let _ = reply.send(refused);
            return;
        }
        let want = Want {
            agents: true,
            ..navigation(path, "[mcp] navigate failed")
        };
        self.open_folder_in(side, want);
        self.answer_once_open(Asked::Navigate, reply);
    }

    /// Go to `path`, a folder or a file in one, for a script.
    pub(in crate::app) fn navigate(&mut self, path: &str, err_prefix: &'static str) {
        self.open_folder(navigation(path, err_prefix));
    }

    /// Answer with the end of the opening just begun. In a mounted archive it
    /// has ended already.
    pub(in crate::app) fn answer_once_open(&mut self, asked: Asked, reply: Sender<McpResponse>) {
        let number = self.state.folders.asked;
        let answers = &mut self.runtime.project_mut().folder_answers;
        answers.push(FolderAnswer {
            until: Until::Opened(number),
            asked,
            reply,
        });
        if !self.state.is_opening(self.state.active, number) {
            self.answer_folder(number, Ok(()));
        }
    }

    /// Say where a navigation led. A script's isn't answered, so its context
    /// is written here.
    pub(super) fn say_navigated(&mut self, side: Side) {
        let dir = &self.state.col(side).listing.dir;
        let dir = far_path::shown(dir).unwrap_or_else(|| dir.display().to_string());
        self.state.flash_info(format!("[mcp] navigated to {dir}"));
        self.write_context();
    }

    /// The opening `number` has landed or failed.
    pub(super) fn answer_folder(&mut self, number: u64, landed: Result<(), String>) {
        let answers = &mut self.runtime.project_mut().folder_answers;
        let waits = |a: &FolderAnswer| matches!(a.until, Until::Opened(of) if of == number);
        let Some(at) = answers.iter().position(waits) else {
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

    /// Answer once each column left in `tree`, which has been removed, has been
    /// sent home.
    pub(in crate::app) fn answer_once_home(
        &mut self,
        tree: PathBuf,
        response: McpResponse,
        reply: Sender<McpResponse>,
    ) {
        let answers = &mut self.runtime.project_mut().folder_answers;
        answers.push(FolderAnswer {
            until: Until::Home(tree),
            asked: Asked::Worktree(response),
            reply,
        });
    }

    /// Answer those whose folder won't land now, or whose columns are home.
    /// Nothing wakes the loop for them: what ended the opening did.
    pub(in crate::app) fn settle_folder_answers(&mut self) {
        for project in self.runtime.answers_wait_in() {
            self.in_project(project, Self::settle_projects_answers);
        }
    }

    fn settle_projects_answers(&mut self) {
        let answers = std::mem::take(&mut self.runtime.project_mut().folder_answers);
        let (waiting, ended): (Vec<_>, Vec<_>) =
            answers.into_iter().partition(|answer| match &answer.until {
                Until::Opened(number) => self.state.is_opening(self.state.active, *number),
                Until::Home(tree) => self.may_be_sent_home(tree),
            });
        self.runtime.project_mut().folder_answers = waiting;
        if !ended.is_empty() {
            self.write_context();
        }
        ended.into_iter().for_each(FolderAnswer::end);
    }

    /// What the openings of folders leave for the end of a pass.
    pub(in crate::app) fn settle_folders(&mut self) {
        self.settle_gone_columns();
        self.settle_folder_answers();
    }
}
