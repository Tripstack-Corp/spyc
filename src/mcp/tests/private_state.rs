//! What an agent's tools read and reach in spyc's state directory is this
//! user's own (the owner's ruling of 2026-12-14, condition 3): no context
//! file that is a link or another user's is read.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// What of a context naming `/planted` the readers took from `ctx`.
fn planted_seen(ctx: &Path) -> Vec<&'static str> {
    let mut seen = Vec::new();
    if super::super::readers::search_root(ctx).starts_with("/planted") {
        seen.push("search_root");
    }
    if super::super::readers::read_cwd_from_context(ctx).starts_with("/planted") {
        seen.push("cwd");
    }
    if !super::super::readers::read_picks_from_context(ctx)
        .0
        .is_empty()
    {
        seen.push("picks");
    }
    if !super::super::readers::read_inventory_from_context(ctx).is_empty() {
        seen.push("inventory");
    }
    if super::super::readers::read_context_or_empty(ctx).contains("/planted") {
        seen.push("get_spyc_context");
    }
    seen
}

/// The context file an agent's tools read is this user's own: one that is a
/// link, or another user's, names no directory, pick or inventory item.
#[test]
fn a_context_file_that_is_a_link_or_another_users_is_never_read() {
    let tmp = tempfile::tempdir().unwrap();
    let planted = tmp.path().join("planted.json");
    let ctx = serde_json::json!({
        "root": "/planted",
        "cwd": "/planted",
        "search_root": "/planted",
        "project_home": "/planted",
        "picks": ["/planted/a"],
        "inventory": ["/planted/b"],
    });
    std::fs::write(&planted, ctx.to_string()).unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
    let ctx_path = crate::context::context_path(tmp.path());
    std::os::unix::fs::symlink(&planted, &ctx_path).unwrap();
    assert_eq!(
        planted_seen(&ctx_path),
        [] as [&str; 0],
        "the context was read through a link"
    );
    std::fs::remove_file(&ctx_path).unwrap();
    std::fs::rename(&planted, &ctx_path).unwrap();
    assert_eq!(
        planted_seen(&ctx_path).len(),
        5,
        "premise: this user's context is read"
    );
    let other = rustix::process::getuid().as_raw() + 1;
    assert_eq!(
        crate::state::private::as_uid(other, || planted_seen(&ctx_path)),
        [] as [&str; 0],
        "another user's context was read"
    );
}
