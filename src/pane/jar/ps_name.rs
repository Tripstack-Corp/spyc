//! The name a tab's jar shows in `ps`.

/// The jar's name in `ps`: `spyc-jar` and the program the tab runs, `command`'s
/// first word or, for a tab with none, `shell`, without its directory.
pub(super) fn jar_name(command: &str, shell: &str) -> String {
    let words = shlex::split(command)
        .unwrap_or_else(|| command.split_whitespace().map(String::from).collect());
    let assignment = |w: &str| {
        w.split_once('=').is_some_and(|(k, _)| {
            !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let word = words
        .iter()
        .map(String::as_str)
        .find(|w| !matches!(*w, "exec" | "env" | "command") && !assignment(w))
        .unwrap_or(shell);
    let program: String = word
        .rsplit('/')
        .next()
        .unwrap_or(word)
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .take(32)
        .collect();
    if program.is_empty() {
        "spyc-jar".into()
    } else {
        format!("spyc-jar {program}")
    }
}
