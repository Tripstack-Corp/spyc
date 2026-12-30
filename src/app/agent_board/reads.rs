//! What agents read of their project's board (`read_board`, #817): the loop's
//! side of the call. What is given, and how often, is
//! [`crate::agent::board_reads`]'s.
//!
//! The boards' thread looks at the file first, so an agent has what another spyc
//! wrote a moment ago, and the loop waits for no disk. The answer is what there
//! is then: no read waits for a post, and no post tells an agent of anything.

use std::sync::mpsc::Sender;
use std::time::Instant;

use super::super::App;
use super::super::state::ProjectId;
use super::posts::{refusal, when};
use crate::agent::board_reads::{Asked, Reader};
use crate::mcp_cmd::McpResponse;
use crate::state::boards::Write;

/// A read whose board is being looked at.
pub(super) struct Reading {
    number: u64,
    reader: Reader,
    asked: Asked,
    reply: Sender<McpResponse>,
}

/// The reads on their way, and how many there were.
#[derive(Default)]
pub(super) struct Reads {
    waiting: Vec<Reading>,
    last: u64,
}

/// Why no agent of a project is given anything, by its settings.
const OFF: &str = "agents don't read this project's board: the settings say so. Don't ask again.";

fn refused(why: &str) -> McpResponse {
    McpResponse::Error {
        message: format!("read_board: {why}"),
    }
}

impl App {
    /// Whether the agents of `project` read each other's posts.
    pub(super) fn agents_read(&self, project: ProjectId) -> bool {
        let project = self.state.project(project);
        project.is_some_and(|project| project.config.board.agents_read)
    }

    /// `read_board` from the connection `conn` of the agent in `pane_id`, bound
    /// to `caller`. The board is that of the tab's project. A refusal is answered
    /// here, and the rest once the board was looked at.
    pub(in crate::app) fn read_board(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        conn: Option<u64>,
        asked: Asked,
        reply: Sender<McpResponse>,
    ) {
        let reader = match self.reader(caller, pane_id, conn) {
            Ok(reader) => reader,
            Err(why) => {
                let _ = reply.send(refused(&why));
                return;
            }
        };
        let reads = &mut self.runtime.pickers.boards.files.reads;
        reads.last += 1;
        let number = reads.last;
        let whose = reader.whose.clone();
        reads.waiting.push(Reading {
            number,
            reader,
            asked,
            reply,
        });
        if let Err(why) = self.write_on_board(Write::Read(whose, number)) {
            self.answer_read(number, Err(why));
        }
    }

    /// Who the agent in `pane_id` is to the board it may read, or why it may not.
    fn reader(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        conn: Option<u64>,
    ) -> Result<Reader, String> {
        let holder = self.runtime.project_of_pane(pane_id);
        let tab = self.runtime.tab_of_pane(pane_id);
        let ended = tab.is_some_and(|(_, entry)| entry.pane.is_closed());
        if let Some(why) = refusal(caller, holder, ended) {
            return Err(why.to_owned());
        }
        let project = holder.ok_or("your tab isn't open in this spyc")?;
        if !self.agents_read(project) {
            return Err(OFF.to_owned());
        }
        self.state.board_posts.may_read(pane_id, Instant::now())?;
        Ok(Reader {
            whose: self.board_of(project),
            tab: pane_id.to_owned(),
            conn,
        })
    }

    /// Answer read `number`, its board having been `looked` at.
    pub(super) fn answer_read(&mut self, number: u64, looked: Result<(), String>) {
        let waiting = &mut self.runtime.pickers.boards.files.reads.waiting;
        let Some(n) = waiting.iter().position(|read| read.number == number) else {
            return;
        };
        let read = waiting.remove(n);
        let project = self.runtime.project_of_pane(&read.reader.tab);
        if project.is_some_and(|project| !self.agents_read(project)) {
            // Turned off since it asked.
            let _ = read.reply.send(refused(OFF));
            return;
        }
        let posts = &mut self.state.board_posts;
        let was = posts.marks_of(&read.reader);
        let given =
            looked.and_then(|()| posts.read(&read.reader, read.asked, Instant::now(), &when));
        let sent = read.reply.send(match given {
            Ok(message) => McpResponse::Ok { message },
            Err(why) => refused(&why),
        });
        // Its call has given up, as when spyc was away in an editor.
        if sent.is_err() {
            posts.put_back(&read.reader, was);
        }
    }
}
