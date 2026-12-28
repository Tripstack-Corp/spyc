//! Guard: a test's tabs and captures run in a jar.
//!
//! Tabs outside a jar are going (#1612), and a test of one shows nothing of
//! what a user's tab does. So a start outside a jar asks [`check`], which
//! fails the test it is on unless [`LIST`] names it. `App::test_app_in_jars`
//! opens a test's tabs in stand-in jars.
//!
//! A test is known by its thread's name. With `--test-threads=1` it runs on the
//! main thread, which names no test, so there nothing is refused.

use super::*;

/// The tests that still start a program outside a jar, one a line, under a
/// `#` heading for each reason. It may only shrink: move a test onto a stand-in
/// jar and take its line out, never add one.
const LIST: &str = "
# About a program outside a jar, or one left running beside it: they go with it.
app::detach::tests::a_detach_that_stays_and_cant_be_saved_says_so_and_is_saved_later
app::detach::tests::a_detach_whose_save_under_another_name_fails_is_saved_later
app::detach::tests::a_quit_warning_names_ctrl_d_only_where_it_keeps_everything_running
app::detach::tests::detach_is_refused_while_a_capture_runs_outside_a_jar
app::detach::tests::detach_is_refused_while_a_tab_runs_outside_a_jar
app::harness_tests::command_settings::a_capture_that_holds_up_a_handover_is_named_by_its_program
app::harness_tests::detach_waits::a_tab_outside_a_jar_is_refused_without_a_wait
app::harness_tests::held_keys::a_tab_started_again_without_a_jar_gets_what_was_typed
app::harness_tests::held_keys::checker::a_checkers_random_orders_keep_every_key
app::harness_tests::held_keys::what_is_typed_as_a_tab_restarts_goes_to_the_new_program
app::harness_tests::jar_captures::an_upgrade_in_place_ends_a_task_outside_a_jar_not_one_whose_jar_starts
app::harness_tests::jar_start::with_no_usable_jar_a_tab_opened_once_the_user_says_so_runs_without_one
app::harness_tests::never_twice::earlier::a_jars_off_restart_whose_jar_dies_after_its_read_starts_no_second_copy
app::harness_tests::never_twice::earlier::a_restore_beside_what_a_jarless_tab_left_names_no_jar
app::harness_tests::never_twice::exited::a_restart_without_jars_right_after_its_programs_exit_asks_nothing
app::harness_tests::never_twice::exited::a_restart_without_jars_right_after_its_programs_exit_is_not_refused
app::harness_tests::never_twice::failed_first::a_mid_start_save_whose_restore_failed_first_never_restarts
app::harness_tests::never_twice::failed_first::a_restart_after_a_restart_that_failed_first_looks_for_the_program
app::harness_tests::never_twice::failed_first::a_restart_after_a_restore_that_failed_first_looks_for_the_program
app::harness_tests::never_twice::failed_first::a_restart_after_a_restore_whose_worker_panicked_first_looks_for_the_program
app::harness_tests::never_twice::failed_first::a_save_naming_no_program_whose_restore_failed_first_never_restarts
app::harness_tests::never_twice::failed_first::a_save_of_a_tab_whose_start_failed_first_names_its_program
app::harness_tests::never_twice::failed_first::a_save_of_a_told_tab_whose_start_failed_first_says_it_was_told
app::harness_tests::never_twice::failed_first::the_offer_to_run_without_jars_looks_for_a_failed_tabs_program
app::harness_tests::never_twice::looks_first::a_key_at_a_tab_that_cant_be_restarted_promises_no_restart
app::harness_tests::never_twice::looks_first::a_key_at_an_exited_tab_promises_no_restart_beside_what_may_run
app::harness_tests::never_twice::looks_first::a_start_refused_for_its_long_directory_never_runs_a_second_copy
app::harness_tests::never_twice::looks_first::a_start_that_stops_before_its_look_never_reads_as_ended
app::harness_tests::never_twice::nothing_left::a_closed_tabs_mark_with_jars_off_goes_once_its_program_has_ended
app::harness_tests::never_twice::nothing_left::a_restore_refused_beside_a_marked_program_leaves_its_mark
app::harness_tests::never_twice::refuted::a_hooks_restart_while_a_jars_off_restart_starts_starts_no_copy_beside_it
app::harness_tests::never_twice::refuted::a_second_restart_while_a_jars_off_restart_starts_starts_no_copy_beside_it
app::harness_tests::never_twice::replaced::running_without_a_jar_beside_a_start_in_flight_lands_nothing_stale_on_the_tab
app::harness_tests::never_twice::restarting_with_jars_off_ends_the_program_in_its_jar_first
app::harness_tests::never_twice::starting::a_hooks_restart_with_jars_off_of_a_tab_still_starting_never_says_it_restarted
app::harness_tests::never_twice::survivors::a_jarless_tab_restored_beside_what_it_left_starts_once_that_has_gone
app::harness_tests::never_twice::survivors::a_jarless_tab_restored_into_a_jar_beside_what_it_left_starts_once_that_has_gone
app::harness_tests::never_twice::survivors::a_tab_restored_beside_a_survivor_with_jars_off_starts_once_it_has_gone
app::harness_tests::never_twice::told_right::a_kept_program_is_a_change_the_autosave_notices
app::harness_tests::never_twice::unnoticed::a_refused_restore_without_a_jar_keeps_that_its_program_was_told_to_end
app::harness_tests::never_twice::unreached::a_jarless_restart_whose_programs_start_cant_be_read_starts_no_second_copy
app::harness_tests::never_twice::unreached::a_restored_tab_whose_record_names_no_jar_process_never_says_its_running_jar_has_gone
app::harness_tests::never_twice::unreached::a_restored_tab_with_a_fact_that_its_jar_ended_says_it_has_gone
app::harness_tests::no_threads::what_a_key_starts_fails_and_says_so
app::harness_tests::pane_info::a_shell_tabs_long_command_is_its_foreground_and_the_shell_what_started
app::harness_tests::program_status::a_job_stopped_before_any_look_takes_its_working_report_with_it
app::harness_tests::project_move::a_detach_is_refused_while_a_tab_of_the_project_runs_outside_a_jar
app::harness_tests::project_move::a_session_with_a_tab_outside_a_jar_isnt_released
app::harness_tests::project_move::a_tab_outside_a_jar_or_past_the_last_isnt_detached
app::harness_tests::project_move::a_taken_tab_whose_conversation_isnt_known_starts_fresh_and_says_so
app::harness_tests::unseen_ends::a_detach_by_name_looks_at_the_project_named
app::harness_tests::unseen_ends::a_detach_is_refused_for_a_program_that_may_still_run
app::harness_tests::unseen_ends::a_detach_with_a_program_seen_to_end_is_not_refused
app::harness_tests::unseen_ends::a_project_whose_program_was_seen_to_end_closes_with_no_question
app::harness_tests::unseen_ends::a_quit_asks_about_a_program_that_may_still_run
app::harness_tests::unseen_ends::a_quit_counts_the_programs_that_may_still_run
app::harness_tests::unseen_ends::a_quit_names_a_program_that_may_still_run_beside_one_that_does
app::harness_tests::unseen_ends::a_quit_with_a_program_seen_to_end_asks_nothing
app::harness_tests::unseen_ends::a_refusal_names_the_project_of_a_tab_out_of_view
app::harness_tests::unseen_ends::a_tab_whose_program_was_seen_to_end_closes_with_no_question
app::harness_tests::unseen_ends::closing_a_project_asks_about_a_program_that_may_still_run
app::harness_tests::unseen_ends::closing_a_tab_asks_about_a_program_that_may_still_run
app::harness_tests::unseen_ends::ctrl_a_shift_k_asks_about_a_program_that_may_still_run
app::harness_tests::unseen_ends::pane_to_task_asks_about_a_program_that_may_still_run
app::harness_tests::unseen_ends::the_first_press_of_a_quit_names_a_program_that_may_still_run
app::harness_tests::upgrade_answers::an_upgrade_in_place_is_refused_for_what_runs_outside_a_jar
app::jarless::tests::a_tab_whose_jar_may_still_run_is_not_started_without_one
app::mouse::confirm_click_tests::a_click_on_the_menus_close_row_asks_about_a_program_that_may_still_run

# They save or restore a tab, whose record names its jar: a stand-in is taken
# back by nobody, so each is to be read first.
app::harness_tests::attach_asks::a_second_project_a_save_didnt_name_yet_comes_as_a_project
app::harness_tests::attach_asks::a_session_in_a_live_terminal_is_asked_about_and_a_yes_brings_its_projects
app::harness_tests::attach_asks::a_session_no_live_terminal_has_is_taken_unasked
app::harness_tests::attach_asks::a_yes_holds_once_the_terminal_has_gone
app::harness_tests::attach_asks::attach_tab_asks_and_a_yes_brings_its_tabs
app::harness_tests::attach_asks::the_question_waits_for_an_open_prompt_and_for_its_frame
app::harness_tests::autosave::a_change_held_back_by_a_detach_is_saved_once_it_stays
app::harness_tests::autosave::a_change_while_saves_fail_is_tried_within_the_debounce
app::harness_tests::autosave::a_failed_autosave_is_said_once_and_tried_again_with_no_change
app::harness_tests::autosave::a_failed_save_of_a_session_with_nothing_left_isnt_tried_for_ever
app::harness_tests::autosave::a_kept_release_that_cant_be_saved_says_why_and_is_saved_later
app::harness_tests::autosave::a_landed_starts_save_that_fails_waits_to_be_tried_again
app::harness_tests::autosave::a_retry_that_fails_as_keys_are_typed_is_no_first_failure
app::harness_tests::autosave::a_save_in_place_that_fails_waits_to_be_tried_again
app::harness_tests::autosave::a_save_that_keeps_failing_is_tried_ever_more_rarely_to_once_a_minute
app::harness_tests::autosave_worker::a_quit_saves_over_an_autosave_the_disk_still_holds
app::harness_tests::autosave_worker::a_start_that_lands_as_an_autosave_is_in_flight_is_saved_right_after_it
app::harness_tests::autosave_worker::a_tab_closed_while_an_autosave_reads_is_left_out_of_the_next
app::harness_tests::claude_home::a_restored_claude_tab_resumes_from_the_home_it_was_saved_with
app::harness_tests::codex_pins::a_tab_back_in_its_conversation_is_never_given_the_next_tabs
app::harness_tests::codex_pins::a_tab_left_alone_is_never_given_the_next_tabs
app::harness_tests::codex_pins::a_tab_opened_by_hand_and_gone_back_is_saved_with_its_conversation
app::harness_tests::hostile_label::a_restore_brings_the_label_back_as_given
app::harness_tests::manifest_v2::a_background_projects_tab_is_worth_saving
app::harness_tests::manifest_v2::a_conversation_another_running_spyc_holds_starts_fresh
app::harness_tests::manifest_v2::a_conversation_held_by_a_spyc_that_has_gone_resumes
app::harness_tests::manifest_v2::a_copy_of_a_claude_tab_written_with_resume_equals_resumes_nothing
app::harness_tests::manifest_v2::a_fresh_tab_drops_the_resume_its_command_saved
app::harness_tests::manifest_v2::a_manifest_with_a_gone_project_restores_the_rest_as_a_copy
app::harness_tests::manifest_v2::a_project_out_of_view_inside_an_archive_comes_back_beside_it
app::harness_tests::manifest_v2::a_project_out_of_views_unopened_tabs_are_counted
app::harness_tests::manifest_v2::a_restore_puts_column_a_back_where_it_was
app::harness_tests::manifest_v2::a_restored_project_out_of_view_is_configured_by_its_file
app::harness_tests::manifest_v2::a_restored_project_with_a_broken_repo_rc_keeps_the_users_own_settings
app::harness_tests::manifest_v2::a_restored_projects_config_error_is_named
app::harness_tests::manifest_v2::a_running_copys_projects_out_of_view_start_their_agents_fresh
app::harness_tests::manifest_v2::a_save_writes_a_manifest_of_this_version
app::harness_tests::manifest_v2::a_saved_session_is_one_2_4_0_skips
app::harness_tests::manifest_v2::a_second_project_at_the_same_home_stays_shut
app::harness_tests::manifest_v2::a_two_project_manifest_restores_every_project
app::harness_tests::manifest_v2::a_version_1_session_still_restores
app::harness_tests::manifest_v2::every_open_project_is_saved
app::harness_tests::manifest_v2::quoted_arguments_come_back_from_a_save_and_a_restore_as_given
app::harness_tests::manifest_v2::restoring_a_running_manifest_makes_a_copy_whose_agents_start_fresh
app::harness_tests::manifest_v2::restoring_a_session_2_x_saved_says_2_x_can_no_longer_restore_it
app::harness_tests::manifest_v2::restoring_a_version_1_session_says_2_x_can_no_longer_restore_it
app::harness_tests::manifest_v2::restoring_every_project_adopts_the_file
app::harness_tests::manifest_v2::unopened_tabs_stay_with_their_project
app::harness_tests::manifest_v2::with_the_active_project_gone_the_rest_restore_as_a_copy
app::harness_tests::pane_fork::a_codex_tab_forks_its_conversation_into_a_new_tab
app::harness_tests::pane_fork::a_codex_tab_with_no_conversation_yet_is_not_forked
app::harness_tests::pane_fork::a_conversation_two_tabs_share_still_forks
app::harness_tests::pane_fork::a_shell_tab_forks_into_a_copy_at_its_live_cwd
app::harness_tests::pane_fork::an_agent_that_cannot_branch_opens_nothing
app::harness_tests::pane_fork::codex_fork_preserves_the_requested_settings_in_the_child_argv
app::harness_tests::pane_fork::codex_refuses_ambiguous_fork_and_restore_without_replacing_live_tabs
app::harness_tests::pane_fork::codex_restore_preserves_the_requested_settings_in_the_child_argv
app::harness_tests::projects_reopen::a_closed_project_is_listed_and_its_number_reopens_it
app::harness_tests::projects_reopen::a_closed_project_is_saved_with_the_session
app::harness_tests::projects_reopen::a_project_an_earlier_spyc_had_open_is_listed_and_reopens
app::harness_tests::projects_reopen::a_project_closed_twice_is_kept_once
app::harness_tests::projects_reopen::a_reopened_idless_codex_where_a_codex_here_runs_starts_fresh
app::harness_tests::projects_reopen::a_reopened_project_is_no_longer_kept_as_closed
app::harness_tests::projects_reopen::a_reopened_tab_whose_conversation_a_tab_here_is_in_starts_fresh
app::harness_tests::projects_reopen::a_reopened_tab_whose_conversation_another_spyc_is_in_starts_fresh
app::harness_tests::projects_reopen::reopened_tabs_whose_conversations_arent_known_start_fresh
app::harness_tests::restart_resume::a_claude_tab_never_restarts_into_another_tabs_conversation
app::harness_tests::restart_resume::a_claude_tab_opened_with_resume_equals_saves_and_restarts_without_it
app::harness_tests::restart_resume::a_claude_tab_with_no_conversation_restarts_fresh_and_says_so
app::harness_tests::restart_resume::a_codex_tab_restarts_into_its_rollout
app::harness_tests::restart_resume::a_codex_tab_whose_conversation_isnt_known_restarts_fresh_and_says_so
app::harness_tests::restart_resume::a_codex_tab_with_no_known_home_still_restarts_fresh
app::harness_tests::restart_resume::a_conversation_two_tabs_are_pinned_to_restarts_in_the_first
app::harness_tests::restart_resume::a_resumed_tab_keeps_its_scope_claims
app::harness_tests::restart_resume::a_shell_running_claude_restarts_its_shell_and_types_nothing
app::harness_tests::restart_resume::an_earlier_projects_tab_keeps_its_conversation
app::harness_tests::restart_resume::the_confirm_for_a_running_claude_tab_says_it_resumes
app::harness_tests::restart_resume::the_confirm_for_a_working_claude_tab_says_so
app::harness_tests::restart_resume::the_hooks_restart_resumes_the_tabs_own_conversation
app::harness_tests::restart_resume::two_claude_tabs_in_one_directory_each_restart_into_their_own_conversation
app::harness_tests::restart_resume::two_unpinned_claude_tabs_give_one_conversation_to_the_first
app::harness_tests::restore_prompts::a_command_with_options_and_no_prompt_starts_at_every_restore
app::harness_tests::restore_prompts::a_restore_starts_an_agent_given_no_prompt
app::harness_tests::restore_prompts::a_restore_with_no_known_conversation_sends_no_prompt_again
app::harness_tests::restore_prompts::a_tab_held_for_its_prompt_is_saved_as_it_was
app::harness_tests::restore_prompts::a_tab_whose_conversation_is_known_is_resumed_without_its_prompt
app::harness_tests::restore_prompts::a_tab_whose_program_may_still_run_isnt_only_held_for_its_prompt
app::harness_tests::restore_prompts::a_tab_whose_prompt_spyc_cant_leave_out_is_held
app::harness_tests::restore_prompts::a_tab_whose_resume_spyc_cant_tell_is_held
app::harness_tests::restore_prompts::a_wrapper_given_a_prompt_starts_as_written
app::harness_tests::restore_prompts::an_agy_tab_whose_conversation_is_known_is_resumed_without_its_prompt
app::harness_tests::restore_prompts::handed_over::an_ended_agents_tab_comes_back_ended_from_a_handover_alone
app::harness_tests::saved_in_time::a_closed_terminal_gives_up_a_save_that_never_lands
app::harness_tests::saved_in_time::a_closed_terminal_waits_for_the_autosave_in_flight
app::harness_tests::saved_in_time::a_new_name_alone_is_saved
app::harness_tests::saved_in_time::each_change_to_what_the_file_holds_moves_the_fingerprint
app::harness_tests::session_restore::a_refused_selected_tab_falls_forward_and_new_restore_clears_old_refusals
app::harness_tests::session_restore::a_refused_tab_does_not_prevent_layout_or_scope_restore
app::harness_tests::session_restore::a_restored_agy_tab_keeps_its_conversation_through_the_next_save
app::harness_tests::session_restore::a_restored_tab_takes_back_its_saved_pane_id
app::harness_tests::session_restore::a_saved_pane_id_is_taken_back_only_once
app::harness_tests::session_restore::mixed_restore_opens_valid_tabs_and_keeps_active_tab_identity
app::harness_tests::session_restore::partial_restore_preserves_refused_metadata_on_save_and_second_restore
app::harness_tests::session_restore::unopened_tabs_survive_debounced_autosave_without_live_panes
app::harness_tests::sessions_elsewhere::a_copy_of_a_session_running_here_starts_its_shell_and_agent_but_no_command
app::harness_tests::sessions_elsewhere::a_copy_of_a_session_saved_elsewhere_starts_its_shell_and_agent_but_no_command
app::harness_tests::sessions_elsewhere::a_restart_starts_the_program_a_copy_left_unstarted
app::harness_tests::sessions_elsewhere::a_session_saved_before_a_restart_is_taken_over_on_t
app::harness_tests::sessions_elsewhere::a_session_whose_taker_died_mid_take_can_be_taken_over
app::harness_tests::sessions_elsewhere::a_take_claims_past_the_highest_claim_never_into_a_gap
app::harness_tests::sessions_elsewhere::a_take_over_after_another_spyc_took_the_session_is_refused
app::harness_tests::sessions_elsewhere::a_take_over_writes_the_takers_pid_and_start_at_the_take
app::harness_tests::sessions_elsewhere::a_version_2_session_restores_and_resumes_with_no_question
app::harness_tests::sessions_elsewhere::held::a_copy_holds_back_a_wrapped_agent_and_an_agent_resuming_a_conversation
app::harness_tests::sessions_elsewhere::held::a_copy_holds_every_command_spyc_didnt_build_and_starts_what_it_did
app::harness_tests::sessions_elsewhere::held::a_copy_of_a_session_running_here_starts_its_tabs_in_the_projects_environment
app::harness_tests::sessions_elsewhere::held::a_copy_starts_a_built_agent_as_this_machines_path_finds_it
app::harness_tests::sessions_elsewhere::held::a_copy_starts_its_tabs_through_this_machines_shell_never_the_saved_one
app::harness_tests::sessions_elsewhere::held::a_copy_starts_only_a_tab_marked_with_a_json_true
app::harness_tests::sessions_elsewhere::held::a_copy_starts_only_the_exact_text_of_the_shell
app::harness_tests::sessions_elsewhere::held::a_copy_starts_the_users_own_shell_and_holds_everything_else
app::harness_tests::sessions_elsewhere::held::a_copys_own_starts_leave_out_the_saved_env_and_zdotdir
app::harness_tests::sessions_elsewhere::held::a_copys_own_tab_and_its_restart_have_this_machines_shell_as_shell
app::harness_tests::sessions_elsewhere::held::a_copys_own_tab_restarts_through_this_machines_shell_without_the_saved_env
app::harness_tests::sessions_elsewhere::held::a_copys_own_zsh_never_reads_the_saved_zdotdir
app::harness_tests::sessions_elsewhere::held::a_copys_project_attached_keeps_its_held_program_unstarted
app::harness_tests::sessions_elsewhere::held::a_copys_project_reopened_keeps_its_held_program_unstarted
app::harness_tests::sessions_elsewhere::held::a_copys_shell_is_this_machines_shell_whatever_the_saved_path_finds
app::harness_tests::sessions_elsewhere::held::a_copys_tabs_attached_keep_the_held_program_unstarted
app::harness_tests::sessions_elsewhere::held::a_fork_and_a_hooks_restart_keep_the_mark_they_had
app::harness_tests::sessions_elsewhere::held::a_held_agent_tab_restarts_as_its_saved_command_argument_for_argument
app::harness_tests::sessions_elsewhere::held::a_held_program_started_by_a_restart_is_started_by_a_later_restore
app::harness_tests::sessions_elsewhere::held::a_held_tab_restarts_as_saved_in_the_saved_environment
app::harness_tests::sessions_elsewhere::held::a_held_tab_restarts_through_the_saved_shell
app::harness_tests::sessions_elsewhere::held::a_held_tab_restarts_with_the_saved_env_and_zdotdir
app::harness_tests::sessions_elsewhere::held::a_held_tab_restarts_with_the_saved_shell_as_shell
app::harness_tests::sessions_elsewhere::held::a_restore_of_a_copys_own_record_keeps_its_held_program_unstarted
app::harness_tests::sessions_elsewhere::held::a_session_jars_own_restore_of_a_copys_record_keeps_its_held_program_unstarted
app::harness_tests::sessions_elsewhere::held::only_a_command_spyc_built_is_saved_as_built
app::harness_tests::sessions_elsewhere::held::own_env::a_bare_shell_is_found_on_spycs_own_path
app::harness_tests::sessions_elsewhere::held::own_env::a_copy_saves_this_machines_environment_and_its_record_brings_none_back
app::harness_tests::sessions_elsewhere::held::own_env::a_copys_agent_never_finds_its_interpreter_on_the_saved_path
app::harness_tests::sessions_elsewhere::held::own_env::a_copys_bash_never_runs_the_saved_bash_env_or_prompt_command
app::harness_tests::sessions_elsewhere::held::own_env::a_copys_own_starts_get_none_of_the_saved_variables
app::harness_tests::sessions_elsewhere::held::own_env::a_copys_zsh_never_reads_the_saved_homes_start_up_files
app::harness_tests::sessions_elsewhere::held::own_env::a_fork_of_a_copys_shell_gets_none_of_the_saved_variables
app::harness_tests::sessions_elsewhere::held::own_env::a_held_tab_keeps_every_saved_variable_at_each_ctrl_a_r
app::harness_tests::sessions_elsewhere::held::own_env::a_persons_own_restored_tab_and_its_ctrl_a_r_keep_the_shell_its_project_saved
app::harness_tests::sessions_elsewhere::held::own_env::a_two_project_copy_starts_neither_with_its_variables_and_each_held_tab_gets_its_own
app::harness_tests::sessions_elsewhere::held::own_env::ctrl_a_r_on_a_copys_own_tabs_gets_none_of_the_saved_variables
app::harness_tests::sessions_elsewhere::held::own_env::hooks_on_restart_of_a_copys_claude_gets_none_of_the_saved_variables
app::harness_tests::sessions_elsewhere::held::with_no_shell_here_a_copys_own_tab_never_has_the_saved_shell
app::harness_tests::sessions_elsewhere::left_for_later::a_jar_a_running_spyc_starts_is_left_to_it
app::harness_tests::sessions_elsewhere::left_for_later::a_jar_found_as_the_pick_asked_and_gone_by_its_claim_is_named_ended
app::harness_tests::sessions_elsewhere::left_for_later::a_later_restore_takes_the_task_a_running_spyc_only_kept
app::harness_tests::sessions_elsewhere::left_for_later::a_part_restore_keeps_the_oldest_session_it_left_a_project_in
app::harness_tests::sessions_elsewhere::left_for_later::a_part_restore_without_jars_takes_its_tabs_out_of_the_record_too
app::harness_tests::sessions_elsewhere::left_for_later::a_pick_asks_again_of_a_task_a_running_spyc_names
app::harness_tests::sessions_elsewhere::left_for_later::a_restore_saves_the_task_and_the_closed_project_whose_jars_it_kept
app::harness_tests::sessions_elsewhere::left_for_later::a_restore_that_leaves_a_project_gives_its_claim_up
app::harness_tests::sessions_elsewhere::left_for_later::a_restore_that_leaves_a_project_keeps_its_claim_while_its_copy_is_unsaved
app::harness_tests::sessions_elsewhere::left_for_later::a_restore_that_takes_the_session_keeps_its_claim
app::harness_tests::sessions_elsewhere::left_for_later::a_session_whose_asking_stopped_keeps_its_jars_for_a_later_restore
app::harness_tests::sessions_elsewhere::left_for_later::a_tab_a_running_spyc_runs_no_more_comes_back
app::harness_tests::sessions_elsewhere::left_for_later::reopening_a_closed_project_takes_its_kept_jar_back
app::harness_tests::sessions_elsewhere::left_for_later::session_info_names_a_task_whose_jar_a_restore_kept
app::harness_tests::sessions_elsewhere::left_for_later::the_spyc_that_takes_the_session_on_holds_a_closed_projects_kept_jar
app::harness_tests::sessions_elsewhere::of_two_spycs_taking_one_session_over_only_one_does
app::harness_tests::sessions_elsewhere::of_two_spycs_taking_over_a_dead_takers_session_only_one_does
app::harness_tests::sessions_elsewhere::prompts::a_copy_of_a_session_running_here_holds_agents_given_a_prompt
app::harness_tests::sessions_elsewhere::prompts::a_tab_held_for_its_prompt_says_so_and_a_restart_sends_it
app::harness_tests::sessions_elsewhere::prompts::a_tab_held_for_its_session_says_so
app::harness_tests::sessions_elsewhere::saved_since::a_jar_another_spyc_held_as_the_picker_asked_is_named_ended_once_gone
app::harness_tests::sessions_elsewhere::saved_since::a_session_its_gone_spyc_saved_again_comes_back_as_saved_last
app::harness_tests::sessions_elsewhere::saved_since::a_session_its_gone_spyc_saved_twice_in_a_second_comes_back_as_saved_last
app::harness_tests::sessions_elsewhere::start_held::a_tab_gone_since_the_question_is_not_started_again
app::harness_tests::sessions_elsewhere::start_held::a_y_typed_before_the_question_is_drawn_starts_none
app::harness_tests::sessions_elsewhere::start_held::another_projects_held_tabs_stay_held
app::harness_tests::sessions_elsewhere::start_held::only_a_held_tabs_menu_offers_it
app::harness_tests::sessions_elsewhere::start_held::start_held_asks_naming_each_command_and_only_y_starts_them
app::harness_tests::sessions_elsewhere::start_held::start_held_starts_every_held_tab_once
app::harness_tests::sessions_elsewhere::t_asks_again_naming_a_claim_made_after_the_question
app::harness_tests::sessions_elsewhere::t_takes_over_a_session_whose_claim_the_question_showed
app::harness_tests::setenv::a_restored_project_starts_its_tabs_with_its_variables
app::harness_tests::start_fresh::a_codex_command_that_must_go_on_in_the_last_conversation_isnt_restarted
app::harness_tests::start_fresh::a_prompt_that_reads_last_is_restarted
app::harness_tests::start_fresh::a_restore_starts_an_agent_whose_conversation_isnt_known_fresh_and_says_so
app::harness_tests::start_fresh::a_startup_tabs_last_conversation_is_the_first_starts_alone
app::harness_tests::start_fresh::a_task_made_a_tab_restarts_fresh
app::harness_tests::start_fresh::a_typed_last_conversation_is_the_first_starts_alone
app::harness_tests::start_fresh::a_zot_tab_that_names_its_session_goes_back_to_it
app::harness_tests::start_fresh::several_tabs_started_fresh_are_said_at_once
app::session::tests::a_closed_project_moves_the_autosave_fingerprint
app::session::tests::a_closing_projects_snapshot_leaves_another_projects_conversation
app::session::tests::a_closing_projects_snapshot_leaves_another_tabs_matched_conversation
app::session::tests::a_live_codex_tab_saves_the_rollout_uuid_it_is_pinned_to
app::session::tests::a_new_pane_id_moves_the_autosave_fingerprint
app::session::tests::a_new_start_dir_moves_the_autosave_fingerprint
app::session::tests::a_pin_arriving_moves_the_autosave_fingerprint
app::session::tests::a_pinned_agy_tab_saves_its_pin_before_agy_writes_it
app::session::tests::a_pinned_claude_tab_saves_its_own_conversation_before_claude_writes_it
app::session::tests::a_tab_in_a_background_project_moves_the_autosave_fingerprint
app::session::tests::a_tab_whose_pin_is_an_earlier_tabs_saves_the_conversation_it_printed
app::session::tests::a_transcript_older_than_the_tab_is_not_its_conversation
app::session::tests::an_ended_claude_tab_saves_the_conversation_it_printed
app::session::tests::an_unpinned_agy_tab_never_borrows_an_older_conversation
app::session::tests::an_unpinned_claude_tab_matches_its_own_record_before_a_written_neighbour
app::session::tests::an_unpinned_claude_tab_never_borrows_another_conversation_before_its_own_exists
app::session::tests::an_unpinned_claude_tab_never_takes_another_running_claudes_conversation
app::session::tests::an_unpinned_claude_tab_saves_its_own_written_conversation
app::session::tests::codex_homes_and_duplicate_ids_survive_a_session_roundtrip
app::session::tests::codex_save_before_home_capture_stays_unopened_on_restore
app::session::tests::navigating_column_a_moves_the_autosave_fingerprint
app::session::tests::once_saved_a_change_with_nothing_left_to_restore_is_saved
app::session::tests::tabs_in_two_projects_pinned_to_one_conversation_do_not_both_save_it
app::session::tests::the_agent_hud_choice_survives_a_session_roundtrip
app::session::tests::the_last_resort_guess_skips_a_running_claudes_conversation
app::session::tests::two_tabs_pinned_to_one_conversation_do_not_both_save_it
app::session::tests::with_no_record_a_conversation_written_since_the_tab_started_is_saved
app::startup_tabs::app_tests::a_deep_gone_cwd_keeps_its_last_component_inside_the_bound
app::startup_tabs::app_tests::a_startup_tab_whose_cwd_is_gone_is_named
app::startup_tabs::app_tests::an_approved_list_opens_unasked_until_it_changes
app::startup_tabs::app_tests::esc_skips_this_launch_and_asks_the_next
app::startup_tabs::app_tests::n_declines_for_this_list_and_opens_the_users_own
app::startup_tabs::app_tests::y_approves_this_list_and_opens_it_instead_of_the_users
";

/// How many tests [`LIST`] names. Lower it with the list, never raise it.
const STILL_OUTSIDE: usize = 293;

/// The tests [`LIST`] names, in its order.
fn listed() -> impl Iterator<Item = &'static str> {
    LIST.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// `pane` is a tab's, just started: [`check`], if its program runs outside a
/// jar. One still starting has none yet, and one that ended or was refused has
/// none to run.
pub(in crate::app) fn check_tab(pane: &crate::pane::Pane) {
    if pane.process_id().is_some() && pane.jar_socket().is_none() {
        check();
    }
}

/// This thread starts a program outside a jar: fail the test it is on, unless
/// it is listed. A thread that names no test fails, but for the main one, which
/// says it checks nothing, past the test's captured output.
pub(in crate::app) fn check() {
    use std::io::Write as _;
    static SAID: std::sync::Once = std::sync::Once::new();
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("(unnamed)");
    if test == "main" {
        SAID.call_once(|| {
            let _ = writeln!(
                std::io::stderr(),
                "jarless_guard: the main thread names no test, so no start outside a jar is refused"
            );
        });
        return;
    }
    assert!(
        test.contains("::"),
        "the thread {test} names no test and starts a program outside a jar: start it on the \
         test's own"
    );
    assert!(
        listed().any(|name| name == test),
        "{test} starts a program outside a jar, which is going (#1612): make its app with \
         `App::test_app_in_jars` and open its tabs with `open_landed_tab_in`"
    );
}

/// Starts something, with a folder for stand-in jars.
type Start = fn(&mut App, &crate::pane::jar::test_dir::TestDir);

/// `start` with an app in `dir` whose tabs would run outside a jar, on a thread
/// named as the test `name`'s: what its panic said, if it did.
fn refused(name: &str, start: Start) -> Option<String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let tmp = crate::pane::jar::test_dir::TestDir::new("jg");
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            crate::state::with_state_root(&dir, || {
                let mut app = App::test_app(dir.clone());
                app.state.active_project_mut().config.pane.jars = false;
                start(&mut app, &tmp);
            });
        })
        .unwrap()
        .join()
        .err()
        .map(|said| *said.downcast::<String>().expect("a formatted panic"))
}

/// Every road to a program outside a jar, each taken by an unlisted test:
/// refused, naming the test and what to do instead.
#[test]
fn an_unlisted_test_starts_nothing_outside_a_jar() {
    const NAME: &str = "app::a_module::a_test_nobody_listed";
    let roads: [(&str, Start); 3] = [
        ("a tab", |app, _| {
            app.open_pane_tab("cat");
        }),
        ("a restart", |app, tmp| {
            app.take_stand_in_jars(tmp);
            assert!(app.open_landed_tab("cat"));
            app.state.active_project_mut().config.pane.jars = false;
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
                .unwrap();
            app.handle_key(key('R')).unwrap();
            app.handle_key(key('y')).unwrap();
        }),
        ("a capture", |app, _| {
            app.start_capture("true", "true", "true");
        }),
    ];
    for (road, start) in roads {
        let said = refused(NAME, start).unwrap_or_else(|| panic!("{road} was let start"));
        assert!(
            said.contains(NAME) && said.contains("test_app_in_jars"),
            "{road}: {said}"
        );
    }
}

/// A thread a test spawned has no test's name for the list to hold, so what it
/// starts outside a jar is refused too.
#[test]
fn a_thread_that_names_no_test_starts_nothing_outside_a_jar() {
    let said = refused("a-thread-of-a-tests", |app, _| {
        app.open_pane_tab("cat");
    });
    let said = said.expect("a tab was let start");
    assert!(said.contains("names no test"), "{said}");
}

/// A tab whose start its jar refused runs nothing, so a test that opened it is
/// told it didn't open, as outside a jar.
#[test]
fn a_tab_whose_start_was_refused_is_not_said_to_have_opened() {
    let tmp = crate::pane::jar::test_dir::TestDir::new("jg");
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        assert!(app.open_landed_tab_in("cat", tmp.path()), "premise");
        assert!(!app.open_landed_tab_in("cat", &tmp.path().join("gone")));
    });
}

/// The list names each test once, and only tests there are: a line left behind
/// by a rename would free its name for another. That a listed test still starts
/// something outside a jar isn't checked here.
#[test]
fn the_list_of_tests_outside_a_jar_only_shrinks() {
    let names: Vec<_> = listed().collect();
    assert_eq!(
        names.len(),
        STILL_OUTSIDE,
        "lower STILL_OUTSIDE with the list; never raise it"
    );
    let distinct: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(distinct.len(), names.len(), "each test is listed once");
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in names {
        let (module, test) = name.rsplit_once("::").expect("a test's full name");
        // The nearest file up the path: a module may be written inside one.
        let mut parts: Vec<_> = module.split("::").collect();
        let text = loop {
            let at = src.join(parts.join("/"));
            let files = [at.with_extension("rs"), at.join("mod.rs")];
            if let Some(file) = files.iter().find(|f| f.is_file()) {
                break std::fs::read_to_string(file).unwrap();
            }
            assert!(parts.pop().is_some(), "no file holds {name}");
        };
        assert!(
            text.contains(&format!("fn {test}(")),
            "{name} is listed and isn't there: a test renamed takes its line along, one gone \
             takes it out"
        );
    }
}
