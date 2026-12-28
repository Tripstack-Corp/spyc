# A test's zsh reads its start-up files here (`src/no_agents.rs`), never the
# user's, and none of the system's after this one: macOS's `/etc/zprofile` puts
# folders in front of PATH (`path_helper`).
unsetopt global_rcs
