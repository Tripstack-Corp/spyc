//! What the loop does for many claims, each on a file in a folder of its own,
//! counted in matches of a glob with a path: a time would tell the machine's
//! load.

use super::*;
use crate::app::claimed_files::matches_in;

const CLAIMS: usize = 40;

/// How often a glob is matched as the cursor goes to the folder that holds what
/// is claimed, and as that folder's list is read again. Claim `n` has a file and
/// `glob(n)`.
fn matched(glob: impl Fn(usize) -> String) -> (usize, usize) {
    let mut counted = (0, 0);
    files(|t| {
        let home = t.home(0);
        for n in 0..CLAIMS {
            std::fs::create_dir_all(home.join(format!("many/d{n:03}/in"))).unwrap();
        }
        for _ in 0..4 {
            t.agent(0);
        }
        for n in 0..CLAIMS {
            let file = format!("many/d{n:03}/in/f{n:03}.rs");
            claims(t, 0, n % 4, &[&file, &glob(n)]);
        }
        go(t, &home);
        on(t, "top.md");
        settle(t);
        drawn(&mut t.app);
        on(t, "many");
        settle(t);
        counted.0 = matches_in(|| drop(drawn(&mut t.app)));
        assert!(said(t).contains("claims inside:"), "premise");
        go(t, &home);
        on(t, "many");
        settle(t);
        counted.1 = matches_in(|| drop(drawn(&mut t.app)));
    });
    counted
}

/// A glob that every claim has is matched once with each file, and the marks
/// have said by then who is on the row.
#[test]
fn a_glob_many_claims_have_is_matched_once_with_a_file() {
    let (moved, again) = matched(|_| "many/*.rs".to_owned());
    assert_eq!(moved, CLAIMS, "a cursor move");
    assert_eq!(
        again,
        2 * CLAIMS,
        "the list read again: its marks, then its row"
    );
}

/// Globs that can't be on a file, by their plain text, aren't matched with it:
/// the matches grow with the claims, not with their square.
#[test]
fn a_glob_is_matched_only_where_its_plain_text_is() {
    for glob in ["**/own{}*", "**/*own{}*", "*/*own{}*/**"] {
        let (moved, again) = matched(|n| glob.replace("{}", &format!("{n:03}")));
        assert!(moved <= 8 * CLAIMS, "{glob}: a cursor move: {moved}");
        assert!(again <= 16 * CLAIMS, "{glob}: the list read again: {again}");
    }
}
