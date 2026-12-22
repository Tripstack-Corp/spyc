//! Taking over a session saved on another process table (#1848): the
//! question `-r` asks of it, the claim only one spyc wins
//! (`state::sessions::claim`), and making the record and its jars' tokens
//! this table's.

use crate::app::{App, Effect, Mode, Prompt, PromptKind};
use crate::state::sessions::Manifest;
use crate::state::sessions::claim::{self, Shown};

/// How a session is named to a person: its name came off disk, perhaps
/// another machine's, so through the one cleaner (#1868).
fn shown_name(session: &Manifest) -> String {
    if session.name.is_empty() {
        "(unnamed)".to_owned()
    } else {
        spyc_jar::clean::shown_name(&session.name)
    }
}

impl App {
    /// The `-r` picker's choice: a session saved on this process table comes
    /// back at once; one saved on another, where this spyc can't see whether
    /// it still runs, on a person's answer (#1848): take it over, a copy, or
    /// no, the default.
    pub(in crate::app) fn restore_or_ask(&mut self, session: Manifest) -> Vec<Effect> {
        if session.saved_where().is_none() {
            return self.restore_session(&session);
        }
        let shown = claim::shown_claims(&session);
        self.ask_to_take(session, shown, false);
        Vec::new()
    }

    /// Ask what to do with `session`, saved on another table, showing its
    /// holder when that is another table's spyc (`shown`), by its host and
    /// when: `again` when it claimed since the person was last asked.
    fn ask_to_take(&mut self, session: Manifest, shown: Shown, again: bool) {
        let name = shown_name(&session);
        let saved = session.saved_where().unwrap_or_default();
        let question = match shown.newest() {
            None => format!(
                "{name} was {saved}; spyc can't see whether it still runs there. \
                 t: take it over (it doesn't)  c: a copy (it may)  [N]o "
            ),
            Some(claimant) => format!(
                "{}{name} was {saved}, and {} to take it over; spyc can't see whether \
                 either still runs. t: take it over anyway  c: a copy  [N]o ",
                if again {
                    "Claimed since you were asked: "
                } else {
                    ""
                },
                claimant.described(),
            ),
        };
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::RestoreElsewhere(Box::new(session), Box::new(shown)),
            question,
        ));
    }

    /// Take over a session saved on another process table, on a person's
    /// word that it no longer runs there (#1848), as `seen` was when they
    /// were asked, past the claims of other tables' spycs they were `shown`.
    /// The take is one step only one spyc wins (`claim`): a spyc that loses,
    /// or finds the record saved again since, is refused and told why; one
    /// that meets a claim of another table's the person wasn't shown takes
    /// nothing and asks again, naming it. The winner makes the record this
    /// spyc's, its pid and start written at once, and its jars' tokens this
    /// table's, then restores it as it was, in its own file, its
    /// conversations resumed, once its jars have answered off spyc's loop
    /// (#2037).
    pub(in crate::app) fn take_over_session(
        &mut self,
        seen: Manifest,
        shown: &Shown,
    ) -> Vec<Effect> {
        let name = shown_name(&seen);
        let taken = match claim::claim_session(&seen, shown) {
            Ok(Ok(taken)) => taken,
            Ok(Err(refused)) if refused.unseen() => {
                let shown = claim::shown_claims(&seen);
                self.ask_to_take(seen, shown, true);
                return Vec::new();
            }
            Ok(Err(refused)) => {
                self.refused_the_jars_of(&seen);
                self.state
                    .flash_error(format!("{name} wasn't taken over: {}", refused.why()));
                return Vec::new();
            }
            Err(e) => {
                self.state
                    .flash_error(format!("{name} wasn't taken over: {e:#}"));
                return Vec::new();
            }
        };
        let now = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == seen.id);
        if now.as_ref().map(claim::generation) != Some(claim::generation(&seen)) {
            taken.give_up();
            self.state.flash_error(format!(
                "{name} wasn't taken over: it was saved again since you were asked. \
                 `spyc -r` asks again"
            ));
            return Vec::new();
        }
        match self.make_taken_session_ours(seen) {
            Ok(manifest) => {
                self.claimed_the_jars_of(&manifest);
                self.restore_taken_over(manifest)
            }
            Err(e) => {
                taken.give_up();
                self.state
                    .flash_error(format!("{name} wasn't taken over: {e:#}"));
                Vec::new()
            }
        }
    }

    /// Make the record of a session this spyc won the claim on its own: this
    /// table's, with this spyc's pid and start, saved at once, and its jars'
    /// tokens, those its spyc's table keeps (`take_over_token` leaves
    /// another's), this table's. A take that fails gives back the tokens it
    /// took, so the session and its tokens stay the other machine's.
    fn make_taken_session_ours(&self, mut manifest: Manifest) -> anyhow::Result<Manifest> {
        let from = std::mem::replace(
            &mut manifest.process_table,
            crate::proc_group::table::here(),
        );
        manifest.pid = Some(std::process::id());
        manifest.process_started = crate::proc_group::own_start_secs();
        manifest.process_exact = crate::proc_group::own_exact().into();
        let mut taken = Vec::new();
        if let Some(place) = self.runtime.jar_place.as_ref() {
            // Its own jar's token by every address that goes by its name.
            let session = if manifest.name.is_empty() {
                Vec::new()
            } else {
                crate::pane::jar::session::sockets_named(&place.tokens, &manifest.name)
            };
            let tabs = manifest.projects.iter().flat_map(|p| &p.tabs);
            let sockets = tabs
                .flat_map(|t| {
                    let by_id = (!t.pane_id.is_empty()).then(|| place.socket(&t.pane_id));
                    t.jar_socket.clone().into_iter().chain(by_id)
                })
                .chain(manifest.tasks.iter().map(|t| t.jar_socket.clone()))
                .chain(session);
            for socket in sockets {
                match crate::pane::jar::take_over_token(place, &socket, &from) {
                    Ok(token) => taken.extend(token),
                    Err(e) => return Err(crate::pane::jar::give_back_tokens(e, taken)),
                }
            }
        }
        if let Err(e) = crate::state::sessions::save_session(&manifest) {
            return Err(crate::pane::jar::give_back_tokens(e.into(), taken));
        }
        Ok(manifest)
    }
}
