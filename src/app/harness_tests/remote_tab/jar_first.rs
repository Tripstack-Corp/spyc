//! A tab on a host has its program once its jar is there; what needs `spyc` itself
//! there, which follows (#2874), waits for it, says so and goes on by itself.

use super::column::Column;
use super::*;
use crate::app::RunCtx;
use crate::app::scheduler::Deadline;
use crate::remote::ssh::hosts;

#[test]
fn a_folder_there_waits_for_spyc_and_opens_by_itself() {
    let Some(scene) = Scene::new("rt-jar-first-cd") else {
        return;
    };
    scene.run(|scene| {
        let held = scene.holding_spyc();
        let mut on = Column::new(scene);
        let to = format!(":cd {}:{}\n", scene.name, on.srv.display());
        on.keys(&to);
        let mut said = String::new();
        eventually("the prompt row to say what it waits for", || {
            let mut ctx = RunCtx::for_test();
            on.app.settle_folder_notice(ctx.last_refresh, &mut ctx);
            on.app.settle_spyc_on_its_way(ctx.last_refresh, &mut ctx);
            assert_eq!(
                on.app.folder_notice().is_some(),
                ctx.scheduler.at(Deadline::SpycOnItsWay).is_some(),
                "a slow folder there is looked at again, and nothing else is"
            );
            said = on.app.view.spyc_on_its_way.clone().unwrap_or_default();
            !said.is_empty()
        });
        assert!(
            said.contains("on its way to rt-jar-first-cd") && said.contains(" MB so far"),
            "{said:?}"
        );
        assert_ne!(on.title(), on.named("srv"), "premise: it isn't open yet");
        // No other command waits for it: a tab has its program meanwhile.
        let pid = scene.tab(&mut on.app);
        assert!(
            hosts().spyc_follows_for_sure(scene.name),
            "premise: it follows still"
        );
        held.go();
        let then = on.app.land_open_folders();
        on.run(then);
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        let mut ctx = RunCtx::for_test();
        let went = on.app.settle_spyc_on_its_way(ctx.last_refresh, &mut ctx);
        assert!(went, "the row is still taken");
        assert_eq!(on.app.view.spyc_on_its_way, None);
        assert_eq!(ctx.scheduler.at(Deadline::SpycOnItsWay), None, "idle again");
        assert_eq!(scene.start(1), pid);
        scene.close(&mut on.app);
        on.app.run_teardown();
    });
}

/// A quit with it on its way ends the tab as ever, and leaves no program there with
/// its name.
#[test]
fn a_quit_waits_for_no_copy() {
    let Some(scene) = Scene::new("rt-jar-first-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let _held = scene.holding_spyc();
        scene.tab(&mut app);
        let (_, ready) = hosts().connected(scene.name).expect("connected");
        assert!(
            hosts().spyc_follows_for_sure(scene.name),
            "premise: it follows"
        );
        app.run_teardown();
        scene.all_ended();
        assert!(!Path::new(&ready.entry).join("spyc").exists());
    });
}
