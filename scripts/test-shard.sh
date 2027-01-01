#!/usr/bin/env bash
# Runs one part of `make test`, so CI's Linux job can run the parts side by side:
#
#   scripts/test-shard.sh docs               the library tests that read the repo's documentation,
#                                            all that a pull request changing only docs runs
#   scripts/test-shard.sh guards             the library tests that read the source
#   scripts/test-shard.sh remote             the library tests of tabs on another host, the slowest
#   scripts/test-shard.sh lib-slow           the slowest groups of the harness's library tests
#   scripts/test-shard.sh lib-harness        the harness's other library tests
#   scripts/test-shard.sh lib-app            the library tests of the rest of src/app
#   scripts/test-shard.sh lib-rest           every library test in none of the parts above
#   scripts/test-shard.sh programs-sessions  a session and its jars, here and on another host
#   scripts/test-shard.sh programs-rest      every other test of the binaries, the examples
#                                            and tests/*.rs
#   scripts/test-shard.sh lib                the four lib parts in one run: no part of its own
#   scripts/test-shard.sh programs           the two programs parts in one run, as `lib` is
#   scripts/test-shard.sh --check            fail unless the parts hold each test of `make test` once
#
# `--check` is what lets a part be added or moved: a test in no part, or in two, fails it.
# And a test outside `docs` that opens a doc fails its part, on Linux (docs_only.py --watch).
set -euo pipefail
cd "$(dirname "$0")/.."
lib_parts=(lib-slow lib-harness lib-app lib-rest)
programs_parts=(programs-sessions programs-rest)
parts=(docs guards remote lib-slow lib-harness lib-app lib-rest programs-sessions programs-rest)

# A library test whose name holds one of these is a `docs` test, and none of them
# starts the spyc or spyc-jar binary: that part doesn't build them.
docs=(
  app::command_table::tests::every_command_is_documented_for_users
  app::mod_tests::guard_tests::a_per_file_documented_subdir_is_documented_completely
  app::mod_tests::guard_tests::every_app_module_is_in_the_agents_index
  app::mod_tests::guard_tests::traps_
  app::pager_handler::file_view::tests::the_repositorys_own_pages_are_laid_out
  changelog_guards::
  comment_label_guard::
  config::dsl::tests::every_shipped_keymap_example_parses
  config::dsl::tests::the_action_name_table_lists_every_action
  keymap::resolver::tests::documented::
  link_guard::
  pane::jar::guard_tests::the_protocol
  pane::jar::record_tests::checks::the_protocol_documents_a_records_format
  size_guard::agents_md_stays_slim
  size_guard::hub_pages_stay_overviews
  style_guard::
  ui::pager::list_keys::tests::the_documented_boards_name_every_key
)
# A library test whose name holds one of these, and none of those, is a `guards` test:
# one that reads the source, to fail on code wherever it is.
guards=(
  guard
  handover_fault::tests
  app::harness_tests::agent_approval::approval_scan_is_wired_to_the_current_viewport_and_loop
  app::harness_tests::error_drawn_first::the_loops_frame_counts_as_one
  app::harness_tests::jar_orphans::a_pop_up_counts_keys_from_after_its_frame_is_written
  app::harness_tests::jar_signals::no_number_is_signalled_outside_the_listed_sites
  app::harness_tests::pane_program_life::
  app::harness_tests::the_harness_prelude_names_what_it_imports
  app::jar_upgrades::tests::every_upgrade_spyc_asks_for_names_upgrade_targets_entry
  app::landing::tests::the_loop_flashes_a_noted_worker_panic
  app::pane_input::tests::send_effect_uses_the_tested_input_executor
  app::pane_starts::tests::a_retake_closes_its_old_connection_before_it_asks
  app::pane_starts::tests::no_start_with_a_record_reaches_a_pty_around_its_jar
  app::pane_starts::tests::one_function_starts_a_tabs_program_and_checks_first
  app::pane_starts::tests::only_a_worker_asks_for_a_tabs_jar
  app::pre_recv::tests::every_landing_is_drained_by_the_loop_and_every_sender_wakes_it
  app::pre_recv::tests::the_loop_runs_both_phases_before_it_waits
  app::process_cwd::tests::a_foreground_child_is_given_the_focused_columns_directory
  app::process_cwd::tests::the_loop_settles_the_process_cwd
  app::process_cwd::tests::the_pure_layers_never_move_the_process_cwd
  app::startup_commands::tests::the_flag_reaches_the_loop
  app::startup_commands::tests::the_loop_runs_each_command_before_the_next
  app::state::tests::folder::the_install_half_names_nothing_that_reads_the_disk
  archive::read::tests::every_declared_size_allocation_is_capped
  crash_report::tests::the_crash_message_tells_the_link_from_the_file
  fuzz::fuzz_target_registration_tests::
  git::commit_hook_is_current::
  git::lookup_tests::the_build_looks_users_up_with_getpwnam_r
  git::lookup_tests::the_copys_lookup_is_upstreams_as_merged
  git::no_subprocess_git_in_production::
  pane::jar::client_rule_tests::every_client_meets_an_unknown_critical_kind_through_the_one_rule
  pane::jar::connect_refusal_tests::checks::a_client_acts_only_on_reasons_a_jar_answers_a_hello_with
  pane::jar::exit_tests::panicked_is_101
  pane::jar::exit_tests::the_holders_busy_status_is_no_other_exit_of_the_jar
  pane::jar::place::tests::every_jar_socket_is_reached_through_the_ownership_check
  pane::jar::place::tests::every_owners_hello_clears_the_start_mark_first
  pane::jar::place::tests::only_a_tabs_note_or_spyc_jars_marks_a_record_shown
  pane::jar::refusal_tests::checks::no_client_compares_a_refusals_text
  pane::jar::start_tests::checks::no_reader_waits_for_the_end_of_a_pipe_another_spawn_can_hold
  pane::jar::take::tests::a_take_back_asks_its_jar_no_lookup_for_its_pid
  pane::jar::tests::a_jar_ends_only_through_its_end
  pane::jar::tests::every_send_the_jar_makes_answers_a_gone_peer_with_epipe
  pane::jar::tests::every_thread_the_jar_starts_can_be_refused
  pane::jar::tests::no_timer_in_jar_code_is_written_inline
  pane::jar::tests::no_start_that_asks_for_a_jar_launches_the_program_outside_it
  pane::pty_host::shell_tests::no_code_of_spycs_looks_the_user_up_in_a_shared_buffer
  proc_group::tests::no_start_or_boot_time_is_read_but_start_ofs
  state::private_tests::one_check_decides_which_directories_spyc_trusts
  state::sessions::cross_version_tests::every_enum_a_manifest_holds_reads_an_unknown_value
  state::sessions::cross_version_tests::every_manifest_field_has_a_decision_on_the_version
  state::sessions::cross_version_tests::no_type_a_manifest_holds_refuses_a_field_it_doesnt_know
  state::sessions::manifest::tests::every_manifest_written_is_this_version
  state::sessions::saved_path_tests::every_saved_path_keeps_its_bytes
  state::sessions::tests::claude_lookups_never_choose_their_own_home
  state::state_writes_are_atomic::
  terminal::capture_per_test_tests::the_capture_flag_is_reached_only_through_its_helpers
  terminal::key_event_types_tests::suspend_forgets_the_key_reports
  terminal::keyboard_enhancement_tests::resume_pushes_the_flag_onto_the_alt_screen
  terminal::keyboard_enhancement_tests::suspend_pops_and_resume_conditionally_repushes_the_flag
  terminal::mouse_reporting_tests::every_restore_path_writes_the_one_restore_string
  terminal::mouse_reporting_tests::every_restore_undoes_every_mode_spyc_sets
  terminal::mouse_reporting_tests::production_code_never_uses_crossterms_mouse_capture
  ui::emoji_diff::tests::the_frame_loop_runs_the_pass
)
# A library test whose name holds this, and none of those, is a `remote` test.
remote=app::harness_tests::remote_tab::
# A library test whose name holds one of these, and none of those, is a `lib-slow`
# test. These six groups take as long as all the harness's other tests, and the four
# lib parts about as long as each other: weigh a group by a CI log's times before it
# is moved, not by how many tests it has.
slow=(
  app::harness_tests::check_view_3::
  app::harness_tests::large_files::
  app::harness_tests::list_headers::
  app::harness_tests::never_twice::
  app::harness_tests::reopen_preview::
  app::harness_tests::sessions_elsewhere::
)
# The files of tests/ whose tests are `programs-sessions`, each a binary of its own.
# They take as long as all the others with test-jar-differ, which ends
# `programs-rest`: weigh a file by a CI log's times before it is moved.
sessions=(jar_adopt jar_attach remote_host session_jar)
not_docs=()
for d in "${docs[@]}"; do not_docs+=(--skip "$d"); done
not_guards=()
for g in "${guards[@]}"; do not_guards+=(--skip "$g"); done
not_slow=()
for s in "${slow[@]}"; do not_slow+=(--skip "$s"); done
# What each lib part leaves out.
not_lib=(--skip "$remote" "${not_guards[@]}" "${not_docs[@]}")

# cargo takes the files to run and none to leave out, so `programs-rest` names each
# one that isn't above, the other crates' too.
session_files=()
for s in "${sessions[@]}"; do session_files+=(--test "$s"); done
other_files=()
for f in tests/*.rs crates/*/tests/*.rs; do
  f=$(basename "$f" .rs)
  [[ " ${sessions[*]} " = *" $f "* ]] || other_files+=(--test "$f")
done

cargo=(cargo)

# part NAME [ARG...]: that part's tests, with ARG for the test binaries.
part() {
  local name=$1
  shift
  case $name in
    docs) "${cargo[@]}" test --locked --workspace --lib -- "${docs[@]}" "$@" ;;
    guards) "${cargo[@]}" test --locked --workspace --lib -- "${guards[@]}" "${not_docs[@]}" "$@" ;;
    remote) "${cargo[@]}" test --locked --workspace --lib -- "$remote" "${not_guards[@]}" "${not_docs[@]}" "$@" ;;
    lib) "${cargo[@]}" test --locked --workspace --lib -- "${not_lib[@]}" "$@" ;;
    lib-slow) "${cargo[@]}" test --locked --workspace --lib -- "${slow[@]}" "${not_lib[@]}" "$@" ;;
    lib-harness) "${cargo[@]}" test --locked --workspace --lib -- app::harness_tests:: "${not_slow[@]}" "${not_lib[@]}" "$@" ;;
    lib-app) "${cargo[@]}" test --locked --workspace --lib -- app:: --skip app::harness_tests:: "${not_lib[@]}" "$@" ;;
    lib-rest) "${cargo[@]}" test --locked --workspace --lib -- --skip app:: "${not_lib[@]}" "$@" ;;
    programs) "${cargo[@]}" test --locked --workspace --bins --examples --test '*' -- "$@" ;;
    programs-sessions) "${cargo[@]}" test --locked --workspace "${session_files[@]}" -- "$@" ;;
    programs-rest) "${cargo[@]}" test --locked --workspace --bins --examples "${other_files[@]}" -- "$@" ;;
    *)
      echo "usage: scripts/test-shard.sh docs|guards|remote|lib-slow|lib-harness|lib-app|lib-rest|programs-sessions|programs-rest|lib|programs|--check" >&2
      return 2
      ;;
  esac
}

# The names `cargo test` lists, sorted, a name in two binaries kept twice.
names() { grep -E ': (test|bench)$' | sort; }

if [ "${1:-}" = --check ]; then
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  cargo test --locked --workspace --all-targets -- --list | names > "$dir/all"
  for p in "${parts[@]}"; do part "$p" --list; done | names > "$dir/parts"
  [ -s "$dir/all" ] || { echo "no tests listed" >&2; exit 1; }
  diff -u "$dir/all" "$dir/parts" || { echo "the parts don't hold each test once (- in none, + in two)" >&2; exit 1; }
  part lib --list | names > "$dir/lib"
  for p in "${lib_parts[@]}"; do part "$p" --list; done | names > "$dir/lib-parts"
  diff -u "$dir/lib" "$dir/lib-parts" || { echo "lib isn't what the lib parts hold" >&2; exit 1; }
  part programs --list | names > "$dir/programs"
  for p in "${programs_parts[@]}"; do part "$p" --list; done | names > "$dir/programs-parts"
  diff -u "$dir/programs" "$dir/programs-parts" || { echo "programs isn't what the programs parts hold" >&2; exit 1; }
  # A pattern of these that names no test is a test renamed, now in another part.
  part docs --list | names > "$dir/docs"
  part guards --list | names > "$dir/guards"
  part lib-slow --list | names > "$dir/slow"
  for d in "${docs[@]}"; do
    grep -qF -- "$d" "$dir/docs" || { echo "no docs test is named $d" >&2; exit 1; }
  done
  for g in "${guards[@]}"; do
    grep -qF -- "$g" "$dir/guards" || { echo "no guards test is named $g" >&2; exit 1; }
  done
  for s in "${slow[@]}"; do
    grep -qF -- "$s" "$dir/slow" || { echo "no lib-slow test is named $s" >&2; exit 1; }
  done
  echo "$(wc -l < "$dir/all" | tr -d ' ') tests, each in one part"
  exit 0
fi

if [ "${1:-}" != docs ]; then
  # The whole build first, as `make test` makes it: a library test drives the
  # spyc and spyc-jar binaries, which `--lib` alone doesn't build.
  cargo test --locked --workspace --all-targets --no-run
  cargo=(python3 scripts/docs_only.py --watch cargo)
fi
part "${1:-}"
