//! #2788 on another host: a command that its save says had ended stays ended.

use super::ended_away::{Left, ended_with_no_spyc, left_ended};
use super::*;

/// spyc saw it end before it crashed.
#[test]
fn a_far_command_saved_as_ended_isnt_run_again() {
    let Some(scene) = Scene::new("rt-away-ended") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_with_no_spyc(scene, SavedProgramState::Ended, Left::Word);
        let says = "so it wasn't run again";
        left_ended(scene, &mut app, "[exit unknown]", says);
    });
}
