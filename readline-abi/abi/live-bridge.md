# Live-editor audit: GNU readline plugins against ruline

Scope: ruline#8 ("readline ABI: run GNU readline plugins against ruline"),
the ruline half of niubash#775.  `abi/coverage.md` measures whether every GNU
symbol *exists*; this audit records what each symbol a plugin relies on
*does to the line the user is typing* when ruline is the editor.

Before this slice the ABI was standalone: `rl_bind_key` and friends changed
keymaps nothing read, `readline()` ran a stock `Reedline` that ignored them,
`rl_attempted_completion_function` was never called by `readline()`, and
`add_history` entries could not be recalled.  The bridge is two layers:

- **ruline engine** — `HostCommandHandler` (`src/host_command.rs`): an
  `ExecuteHostCommand` payload the installed handler accepts runs
  synchronously inside `read_line` against a `HostLine` (buffer, point,
  mark), with the numeric argument, and returns `Continue`/`Accept`/
  `EndOfFile`; it can ask for a fresh prompt under printed output
  (`on_new_line`) and queue keys (`replay`).  A declined payload suspends
  exactly as before.  Tests: `src/engine.rs` `host_command_*`.
- **readline-abi** — `readline::live` (`src/live.rs`): `AbiEditMode` routes
  keys through the ABI keymaps, `AbiCommandHandler` runs the bound function
  the way `_rl_dispatch_subseq` does, plus line-start hooks, a history
  snapshot and the event hook.  `readline()` uses all of it.  Tests:
  `tests/live_bridge.rs` (the `extern "C"` functions there are the plugins).

## Routing rule

A key is turned into the bytes a terminal sends (`\x14` for `C-t`, `\ef`
for `M-f`, `\e[1;5C` for `C-Right`) and looked up from the keymap GNU would
read it in — the selected emacs keymap, or `vi_insertion_keymap`/
`vi_movement_keymap` for the wrapped vi mode's state.  The result is
compared with the binding those bytes had when the keymaps were initialized
(a snapshot taken once, before any caller can bind):

| Lookup result | Goes to |
| --- | --- |
| unchanged binding | the host's own edit mode (ruline implements GNU's defaults natively) |
| rebound function | `ExecuteHostCommand` → `AbiCommandHandler` → the function |
| macro (`rl_macro_bind`, `"\C-o": "ls\r"`) | `ReedlineEvent::KeySequence`: the text replayed as keys |
| `universal-argument`, `digit-argument` | the engine's `UniversalArgument`/`DigitArgument` |
| `emacs-editing-mode`, `vi-editing-mode` | the engine's `SwitchMode` |
| prefix of changed bindings (`C-x` of a new `C-x q`) | held; the full sequence decides |
| completion commands (`rl_complete`, `M-?`, `M-*`, menu completers) | the ABI when `CompletionRouting` says so (`readline()`: always; default: while a completion hook is installed) |

## Symbol audit

"Live" means verified against the live line by the named test.

| Symbol(s) | Live behaviour | Test |
| --- | --- | --- |
| `rl_bind_keyseq_in_map` (and `rl_bind_key(_in_map)`, `rl_bind_keyseq`, `rl_generic_bind`, `rl_set_key`, which write the same keymap entries; routing reads the entries, not the call) | rebound keys run the bound function against the editor line | `rebound_key_runs_its_function_against_the_live_line`, `multi_key_bindings_hold_their_prefix_until_the_sequence_decides` |
| `rl_add_defun` + `rl_parse_and_bind` (an inputrc `bind` line) | the named function runs like a direct binding | `named_functions_bound_by_parse_and_bind_run_live` |
| `rl_macro_bind` | the macro text is replayed through the editor's keymap | `macros_replay_their_keys_through_the_editor` |
| rebinding back to the default (`rl_bind_key(k, default)`) | the key returns to ruline | `rebound_key_runs_its_function_against_the_live_line` |
| `rl_line_buffer`, `rl_end`, `rl_point`, `rl_mark` | mirrored in before the call, read back after; byte offsets, UTF-8 safe, non-UTF-8 bytes converted lossily | `mark_point_and_output_round_trip`, `multibyte_and_invalid_text_cross_the_boundary` |
| `rl_insert_text`, `rl_delete_text`, `rl_replace_line` | edit the mirrored line; the edit is one ruline undo step | `rebound_key_runs_…`, `multi_key_bindings_…`, engine `host_command_handler_edits_the_line_in_place` |
| `rl_done`, `rl_eof_found` | accept the line (`Signal::Success`, history included) / end input (`Signal::CtrlD`) | `bound_functions_get_the_argument_and_can_accept_or_end_input`, engine `host_command_accept_submits_the_line`, `host_command_end_of_file_drops_the_line` |
| `rl_numeric_arg`, `rl_explicit_arg`, the `count` argument | the engine's numeric argument is passed once, signed, as GNU does | `bound_functions_get_the_argument_…`, engine `host_command_receives_the_numeric_argument_once` |
| `rl_executing_keyseq`, `rl_key_sequence_length`, `rl_executing_keymap`, `rl_executing_key`, `rl_dispatching` | set around the call as `_rl_dispatch_subseq` sets them | `rebound_key_runs_…`, `multi_key_bindings_…` |
| `rl_last_func` | the dispatched function; keys ruline runs natively record their default command (so `rl_complete`'s second TAB lists) | `rebound_key_runs_…`, `rl_attempted_completion_function_completes_the_live_line` |
| `rl_get_keymap`, `rl_editing_mode` | the keymap the key was read in and its mode (emacs 1, vi 0) | `vi_modes_read_the_vi_keymaps` |
| `rl_forced_update_display`, `rl_on_new_line`, `rl_redisplay` | ruline owns the screen: redisplay is deferred to the engine's repaint, `rl_on_new_line` starts a fresh prompt under printed output | `mark_point_and_output_round_trip` |
| `rl_execute_next`, `rl_stuff_char`, `rl_push_macro_input` | pushed input is replayed as keys ahead of the terminal | `pushed_back_input_is_replayed_as_keys`, engine `host_command_replay_keys_queue_as_input` |
| `rl_attempted_completion_function`, `rl_completion_entry_function`, `rl_completion_matches`, `rl_attempted_completion_over` | TAB runs GNU's `rl_complete` on the live line: single match + append char, LCD on several, list on the repeat | `rl_attempted_completion_function_completes_the_live_line`, `rl_completion_entry_function_alone_completes_the_live_line`, `completion_keys_follow_the_routing_policy` |
| `rl_completion_display_matches_hook` | called for the listing; its `rl_forced_update_display` moves the prompt below it | `rl_attempted_completion_function_completes_the_live_line` |
| `rl_startup_hook`, `rl_pre_input_hook` | run with the line mirrored; text and point they leave seed the editor | `line_start_hooks_seed_the_editor` |
| `add_history` & co. | `readline()` recalls the entries (`Up`, searches) from a snapshot | `history_snapshot_recalls_add_history_entries` |
| `rl_event_hook` | `readline()` polls it as ruline's idle callback at `rl_set_keyboard_input_timeout`'s interval; a hook that sets `rl_done` accepts the line | (wiring only; needs a terminal) |
| `rl_message`, `rl_set_prompt`, `rl_save_prompt` | `readline()`'s prompt renders `rl_display_prompt` at every repaint, `\001`/`\002` markers stripped | (wiring only; needs a terminal) |

Engine-only checks also cover a declined payload keeping the old suspension
(`host_command_handler_declines_unknown_payloads`) and point/mark clamping to
character boundaries (`host_command_moves_point_and_mark_without_an_edit`);
the bridge declines payloads that are not its own or that name a keymap it
never dispatched from (`foreign_and_forged_payloads_are_declined`), and runs
a payload a suspended editor returned (`suspended_commands_run_against_the_editor_line`).

## Terminal checks with GNU Readline 8.3 examples

On Linux, build GNU Readline 8.3 separately and set `GNU_SRC` to its build
tree. Run `sh readline-abi/scripts/smoke.sh debug` in the ruline checkout,
then compile the upstream examples against the local headers and library.
FileMan declares its own external allocator, supplied here by GNU's
`xmalloc.o`. No GNU object is part of the ruline library.

```sh
for app in rlkeymaps rltest fileman; do
    cc -include string.h -include stdlib.h -include unistd.h \
       -Ireadline-abi/include "$GNU_SRC/examples/$app.c" "$GNU_SRC/xmalloc.o" \
       -Ltarget/debug -Wl,-rpath,"$PWD/target/debug" -lreadline -o "target/$app"
done
```

Use a terminal with `INPUTRC=/dev/null`. Compare with the same examples
linked against GNU Readline.

- `target/rlkeymaps` exits with status zero.
- In `target/rltest`, enter `alpha`, press Up and Enter, then enter `list`.
  Both entries 0 and 1 should be `alpha`. Enter `quit`.
- In `target/fileman`, type `he`, press Tab and Enter. Look for
  `Display this text.` in the help listing. Enter `quit`.

## Remaining gaps

- **Terminal hooks.** These examples leave event polling and exact prompt
  rendering unverified.
- **Separate state.**  The ABI kill ring, undo list and keyboard-macro
  recorder are not ruline's: a plugin's `rl_yank`/`rl_do_undo` see what ABI
  commands recorded.  The ABI undo list is dropped whenever ruline edited
  the line between two plugin commands, so it never describes stale text.
- **vi command grammar.**  A key rebound in `vi_movement_keymap` is
  dispatched even while ruline's vi grammar waits for an operator's motion
  (GNU reads that motion directly); unchanged keys are unaffected.
- **Input hooks.**  `rl_getc_function`, `rl_input_available_hook` and a
  replaced `rl_redisplay_function` are honoured by the callback loop
  (`rl_callback_read_char`), not by `readline()`, which reads through ruline.
- **Search modes.**  A rebound key pressed while an incremental search is
  open ends the search and runs, as GNU does; one pressed while a
  non-incremental search string is being typed suspends `read_line`, and the
  host runs it with `live::run_suspended_command` (keys it pushes back are
  not replayed on that path).
- **Host integration.** [niubash#775](https://github.com/unixwin/niubash/issues/775)
  records separate host acceptance. The standalone examples do not verify
  which bridge version an embedding executable uses.
