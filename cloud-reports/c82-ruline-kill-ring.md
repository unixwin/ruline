# C82 · Kill-ring behavior in blocking Emacs readline

**73 paired keystroke scripts.** Against GNU Readline 8.3, unmodified `main` had **37 MATCH and 36 DIVERGENCE**. The prototype had **73 MATCH and 0 DIVERGENCE**. All 36 minimized witnesses also passed. These are independent scripts, with overlapping coverage of the same defects. The earlier battery's inputs were unavailable, so there is no one-to-one mapping to its reported failures.

**Largest class — 13 cases crossed two kill rings.** Type `a M-k C-y` with `M-k` bound to kill-region. With the initial mark at zero, both editors remove `a`. GNU yanks it back. On main, the ABI has the killed text but the default yank reads an empty editor clipboard. The prototype returns `a` at byte 1, with no bell. Only one entry is needed to reproduce the failure.

The result applies to individually paced keys in the Unix C `readline()` loop. A separate [queued-input experiment](#queued-input-is-timing-sensitive) found differences when all delays were removed.

## What ran

- Repository `unixwin/ruline`, base `6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c` (remote `main` at branch creation). The original ruline driver was built before source edits and kept separately. Code commits `dd97c44` and `8cf3b6a` are on `codex/c82-ruline-kill-ring`.
- Debian 13, GCC 14.2.0, Python 3.12.14, rustc 1.101.0. The system Readline was 8.2. [build.sh](c82-ruline-kill-ring/build.sh) builds upstream **GNU Readline 8.3** from Debian's [original tarball](https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz) with SHA-256 `fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc`. The checksum matched the [source manifest](https://deb.debian.org/debian/pool/main/r/readline/readline_8.3-4.dsc). No shell served as the oracle.
- [driver.c](c82-ruline-kill-ring/driver.c) is compiled twice, once with each project's own headers and static Readline archive. The Rust build uses `cargo build --locked -p readline-abi`. Both libraries advertise 8.3. Explicit archive paths and `ldd` checks keep the system shared library out of both binaries. The test runs the interactive blocking function, including terminal decoding, keymaps, live dispatch, painting and line acceptance.
- [campaign.py](c82-ruline-kill-ring/campaign.py) starts one child per side per script under a fresh controlling PTY (24 rows × 100 columns, `TERM=xterm`, `LC_ALL=C.UTF-8`, empty configuration via `INPUTRC=/dev/null` and `HOME=/nonexistent`). It waits for a numbered prompt, writes commands 12 ms apart, answers cursor-position requests with column 1 on the current prompt row and drains both output streams through PTY close. A four-second prompt or completion timeout, premature exit or inconsistent snapshot is a harness error. `RET` alone starts a second read in the same child. Repeating all originals at 25 ms produced the same observable states on both builds.
- The last key, reserved `C-^` (hex `1e`), calls a bound observer. It copies the live buffer and `rl_point`, sets `rl_done`, then the driver cross-checks the accepted string and sends the result over a separate pipe. This avoids inferring the cursor from ANSI painting or reading it after `interactive.rs::readline` calls `line::set_line_bytes` and places point at the end.
- **MATCH** requires equal final UTF-8 text, zero-based byte point and total BEL bytes (`07`). Any difference is **DIVERGENCE**. Raw PTY streams are retained, including prompts, ANSI, bells and acceptance. GNU's incremental output and ruline's repaints have different encodings. This comparison tests editing semantics and audible feedback. The two output streams differed byte-for-byte in all 73 full cases on each build.

## Findings and source locations

Paths below refer to the base commit. Each divergent original has one primary classification. Secondary symptoms remain in the traces.

| Class | Cases | Mechanism and source |
|---|---:|---|
| Region and default keys use separate rings | 13 | R02–06, R09–12, R15, R17–18, B07. `readline-abi/src/live.rs::AbiEditMode::route` sends rebound functions to `run_command` and defaults to native Emacs. `readline-abi/src/editing.rs::region_kill_internal` writes to `KILL_RING`. Native `src/core_editor/editor.rs::Editor::{yank,yank_pop,kill_range_to_ring}` use `LocalClipboard` from `src/core_editor/clip_buffer.rs`. `sync_line_in/out` copy line and mark only. A copy can therefore vanish from a yank, be absent from a merged kill, or be skipped on rotation. |
| Missing audible rejection | 8 | Y01–03, Y09–10, B01–02, B10. `src/core_editor/editor.rs::Editor::yank` skips an empty ring. `yank_pop` returns `Inapplicable` for invalid predecessors. Empty backward cuts also produce no BEL. `src/engine.rs::Reedline::process_reedline_events` treats inapplicability as no repaint. GNU `kill.c::rl_yank` and `rl_yank_pop` abort with a bell, and `rl_unix_word_rubout` and `rl_unix_line_discard` ding at byte zero. |
| Empty kill incorrectly continues a chain | 4 | D07–10. `Editor::run_edit_command` assigns the flag from `src/enums.rs::EditCommand::feeds_kill_ring` by command kind. GNU `readline.c:713–716` checks whether the kill counter actually changed. Empty line and word commands can skip `rl_kill_text` entirely. An empty region is different because `kill.c::region_kill_internal` increments the counter even for an empty span. D08 also loses a bell. |
| Numeric arguments | 3 | D12, Y13–14. `src/engine.rs::Reedline::handle_event` repeats native events by the absolute count. GNU `kill.c::rl_kill_line` reverses direction on a negative count. `rl_yank` and `rl_yank_pop` ignore counts. A repeated yank duplicates text and a repeated pop advances too far. |
| Mark after a kill or yank | 3 | R19–21. `Editor::yank` and `yank_pop` omit the pre-insertion mark. `Editor::kill_line` omits GNU's point-to-mark update even for a zero-length forward kill. `src/core_editor/line_buffer.rs::exchange_point_and_mark` then sees an unset or stale mark. R21 observes the error via a later kill-region. |
| Unix word boundaries | 2 | A10–11. `src/edit_mode/emacs.rs::default_emacs_keybindings` binds `C-w` to `CutWordLeft`. `Editor::cut_word_left` uses alphabetic word motion, splitting at punctuation. GNU `kill.c::rl_unix_word_rubout` consumes a non-whitespace run. A12 confirms that Meta-DEL is a different command. |
| Ring lifetime | 2 | Y16–17. `readline-abi/src/interactive.rs::readline` constructs a new `live::abi_editor` on each call. Its native clipboard starts empty. GNU retains slots across calls, with the next kill starting a fresh chain. |
| Undo point after a forward kill | 1 | B09. `src/core_editor/editor.rs::Editor::{update_undo_state,undo}` restore the old cursor with the snapshot. GNU `undo.c::rl_do_undo` reinserts a deletion and leaves point after the restored span. This is visible before another yank. |

Ordinary forward appends, backward prepends and changes of direction already worked in A01–05 and D01–06. Y05–08 and Y11–12 exercised rotation, wrap, selection of the next yank and replacement in the middle of a line. A matching final state can mask a wrong intermediate slot. In R13, for example, the older entry is also what a one-slot ring returns after a pop. R15 reverses the order of producers and exposes the split.

## Prototype

The blocking Emacs editor now uses the ABI ring as the single owner of these commands. `AbiEditMode::blocking_emacs` opts in. `route` recognizes the resolved functions, including the `C-x` submap for backward-kill-line and exchange-point-and-mark. It keeps application rebinding intact. The existing command bodies in `readline-abi/src/editing.rs` already implement direction, slot rotation, mark placement, signed arguments and BEL behavior.

The engine parses a batch before executing it. `DispatchTarget` carries the intervening native key sequence so `run_dispatch` can break accumulation and restore the previous function in execution order. Numeric prefixes leave it alone. A new read resets the merge flag while retaining entries and the selected slot. Bound functions also receive the generation check so a plugin that did no killing ends the chain.

`HostCommandHandler::try_edit` has a default fallback. The ABI handler uses it for recognized in-place commands, so `Reedline::run_host_command` can skip a terminal cursor query and store the far edge of a deletion in the undo snapshot. Functions that can print or accept still take the regular path. The Rust regression tests cover a rebound region and yank on UTF-8, plugin fallback and the cursor after undo. This prototype targets blocking Emacs input. Standalone Rust keybindings, vi and callback mode did not receive the same routing change.

## Existing tests

The same locked workspace command ran serially before and after, including doctests. [Per-target counts and exact failure names](c82-ruline-kill-ring/suite.txt) show **no added failures**. The two added tests passed in both configurations.

| Environment | Revision | Passed | Failed | Ignored | Total |
|---|---|---:|---:|---:|---:|
| Workspace default, `TERM=dumb NO_COLOR=1` | main | 2785 | 10 | 7 | 2802 |
| Same | prototype | 2787 | 10 | 7 | 2804 |
| `TERM=xterm`, `NO_COLOR` unset | main | 2795 | 0 | 7 | 2802 |
| Same | prototype | 2797 | 0 | 7 | 2804 |

The default failures were the same hint-color, palette and painter/resize assertions. The C smoke script and symbol audit succeeded on both builds. Formatting and `cargo clippy --locked -p readline-abi --all-targets -- -D warnings` passed on the branch. Cargo separately warned about the existing duplicate homepage/repository URL.

## How to read the evidence

The [input file](c82-ruline-kill-ring/cases.txt) uses individual literal characters, `SPC` for space, `DEL` for 7f, `C-` for control and `M-` for an ESC prefix. `C-@` sends NUL to set mark. A comma joins one chord, so `C-x,C-x` exchanges point and mark. `M-k` and `M-w` are explicit driver bindings for kill-region and copy-region-as-kill on both sides. `C-w` retains its default Unix word rubout binding. The observer is implicit.

Each result below is `"buffer" / byte point / BEL count`. JSON quoting preserves spaces. In [main.jsonl](c82-ruline-kill-ring/main.jsonl) and [fixed.jsonl](c82-ruline-kill-ring/fixed.jsonl), `hex` is the case input before the observer and `pty_b64` is the exact emitted byte stream for that side. Each replay rechecked the original GNU result and the GNU result for the minimum.

## Minimized divergences

Each witness is a shortest subsequence of its original script under the observed failure signature. The reducer preserves which of buffer and point differ, the signed BEL difference, and whether a point/mark exchange lands inside the GNU line. That last check prevents reducing a nonzero yank mark to the default zero mark. The search removes chunks, then tests every strictly shorter subsequence in increasing length until it finds a witness or exhausts the search. Meta keys and chords stay intact. Literal text can shrink one character at a time.

The baseline run executed **1,034 distinct script pairs** including reduction work. The 36 failures reduced to **25 distinct witnesses**. The replay required 86 distinct pairs because several witnesses also occur as original scripts. Identical inputs share one run. Each baseline minimum also records the two resulting triples for deletion of each successive token in `deletions`, in order. This is minimality under deletion with the specified signature. It does not imply that each minimum preserves every intermediate step. For example, an invalid pop after motion can reduce to a lone invalid pop. The original scripts were all rechecked as well.

| Original IDs | Minimized keys | GNU | main | Fixed replay |
|---|---|---|---|---|
| A10 | `- b C-w` | `"" / 0 / 0` | `"-" / 1 / 0` | MATCH |
| A11 | `/ b C-w` | `"" / 0 / 0` | `"/" / 1 / 0` | MATCH |
| D07 | `a b C-b C-k C-k C-u C-y` | `"a" / 1 / 0` | `"ab" / 2 / 0` | MATCH |
| D08 | `a b C-b C-u C-u C-k C-y` | `"b" / 1 / 1` | `"ab" / 2 / 0` | MATCH |
| D09 | `a b C-b M-d M-d C-u C-y` | `"a" / 1 / 0` | `"ab" / 2 / 0` | MATCH |
| D10 | `a b C-b C-u M-DEL C-k C-y` | `"b" / 1 / 0` | `"ab" / 2 / 0` | MATCH |
| D12 | `a b C-b M-- C-k C-y` | `"ab" / 1 / 0` | `"ab" / 2 / 0` | MATCH |
| Y01 | `C-y` | `"" / 0 / 1` | `"" / 0 / 0` | MATCH |
| Y02, Y03, Y09, Y10, B10 | `M-y` | `"" / 0 / 1` | `"" / 0 / 0` | MATCH |
| Y13 | `b C-u M-2 C-y` | `"b" / 1 / 0` | `"bb" / 2 / 0` | MATCH |
| Y14 | `a C-u b C-u C-y M-2 M-y` | `"a" / 1 / 0` | `"b" / 1 / 0` | MATCH |
| Y16 | `a C-u RET C-y` | `"a" / 1 / 0` | `"" / 0 / 0` | MATCH |
| Y17 | `b C-u RET C-y` | `"b" / 1 / 0` | `"" / 0 / 0` | MATCH |
| R02, R10, R17, R18 | `a M-k C-y` | `"a" / 1 / 0` | `"" / 0 / 0` | MATCH |
| R03, R04, R09 | `b M-k C-y` | `"b" / 1 / 0` | `"" / 0 / 0` | MATCH |
| R05, R06 | `b M-w C-y` | `"bb" / 2 / 0` | `"b" / 1 / 0` | MATCH |
| R11, R12 | `a M-w C-y` | `"aa" / 2 / 0` | `"a" / 1 / 0` | MATCH |
| R15 | `a M-k b C-u C-y M-y` | `"a" / 1 / 0` | `"b" / 1 / 0` | MATCH |
| R19 | `a C-u x C-y C-x,C-x` | `"xa" / 1 / 0` | `"xa" / 2 / 0` | MATCH |
| R20 | `b C-u x C-y C-x,C-x` | `"xb" / 1 / 0` | `"xb" / 2 / 0` | MATCH |
| R21 | `b C-k C-a M-k` | `"" / 0 / 0` | `"b" / 0 / 0` | MATCH |
| B01 | `C-w` | `"" / 0 / 1` | `"" / 0 / 0` | MATCH |
| B02 | `C-u` | `"" / 0 / 1` | `"" / 0 / 0` | MATCH |
| B07 | `é M-k C-y C-x,C-x` | `"é" / 0 / 0` | `"" / 0 / 0` | MATCH |
| B09 | `b C-a M-d C-_` | `"b" / 1 / 0` | `"b" / 0 / 0` | MATCH |

## All paced cases

### Accumulation and separators

| ID | Keys | GNU | main | Main verdict | Fixed verdict |
|---|---|---|---|---|---|
| A01 | `o n e SPC t w o C-w C-w C-y` | `"one two" / 7 / 0` | `"one two" / 7 / 0` | MATCH | MATCH |
| A02 | `a SPC b SPC c C-a M-d M-d C-y` | `"a b c" / 3 / 0` | `"a b c" / 3 / 0` | MATCH | MATCH |
| A03 | `a SPC b SPC c M-DEL M-DEL C-y` | `"a b c" / 5 / 0` | `"a b c" / 5 / 0` | MATCH | MATCH |
| A04 | `a SPC b C-w C-u C-y` | `"a b" / 3 / 0` | `"a b" / 3 / 0` | MATCH | MATCH |
| A05 | `a SPC b C-a M-d C-k C-y` | `"a b" / 3 / 0` | `"a b" / 3 / 0` | MATCH | MATCH |
| A06 | `a SPC b C-w C-b C-w C-y` | `"a " / 1 / 0` | `"a " / 1 / 0` | MATCH | MATCH |
| A07 | `a C-u b C-u C-y` | `"b" / 1 / 0` | `"b" / 1 / 0` | MATCH | MATCH |
| A08 | `a SPC b C-a M-d C-f C-k C-y M-y` | `" a" / 2 / 0` | `" a" / 2 / 0` | MATCH | MATCH |
| A09 | `a SPC b C-w C-e C-u C-y` | `"a " / 2 / 0` | `"a " / 2 / 0` | MATCH | MATCH |
| A10 | `a - b C-w C-y C-y` | `"a-ba-b" / 6 / 0` | `"a-bb" / 4 / 0` | DIVERGENCE | MATCH |
| A11 | `a / b C-w C-y C-y` | `"a/ba/b" / 6 / 0` | `"a/bb" / 4 / 0` | DIVERGENCE | MATCH |
| A12 | `a - b M-DEL C-y C-y` | `"a-bb" / 4 / 0` | `"a-bb" / 4 / 0` | MATCH | MATCH |

### Direction changes and empty kills

| ID | Keys | GNU | main | Main verdict | Fixed verdict |
|---|---|---|---|---|---|
| D01 | `a b C-b C-k C-u C-y` | `"ab" / 2 / 0` | `"ab" / 2 / 0` | MATCH | MATCH |
| D02 | `a b C-b C-u C-k C-y` | `"ab" / 2 / 0` | `"ab" / 2 / 0` | MATCH | MATCH |
| D03 | `l SPC r C-b C-w M-d C-y` | `"l r" / 3 / 0` | `"l r" / 3 / 0` | MATCH | MATCH |
| D04 | `l SPC r C-b M-d C-w C-y` | `"l r" / 3 / 0` | `"l r" / 3 / 0` | MATCH | MATCH |
| D05 | `a SPC b SPC c C-b M-DEL M-d M-DEL C-y` | `"a b c" / 5 / 0` | `"a b c" / 5 / 0` | MATCH | MATCH |
| D06 | `a SPC b SPC c C-b C-w C-k C-u C-y` | `"a b c" / 5 / 0` | `"a b c" / 5 / 0` | MATCH | MATCH |
| D07 | `a b C-b C-k C-k C-u C-y` | `"a" / 1 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| D08 | `a b C-b C-u C-u C-k C-y` | `"b" / 1 / 1` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| D09 | `a b C-b M-d M-d C-u C-y` | `"a" / 1 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| D10 | `a b C-b C-u M-DEL C-k C-y` | `"b" / 1 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| D11 | `a SPC b C-a M-2 M-d C-y` | `"a b" / 3 / 0` | `"a b" / 3 / 0` | MATCH | MATCH |
| D12 | `a b C-b M-- C-k C-y` | `"ab" / 1 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |

### Yank and rotation

| ID | Keys | GNU | main | Main verdict | Fixed verdict |
|---|---|---|---|---|---|
| Y01 | `C-y` | `"" / 0 / 1` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| Y02 | `M-y` | `"" / 0 / 1` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| Y03 | `a C-u M-y` | `"" / 0 / 1` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| Y04 | `a C-u C-y M-y` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| Y05 | `a C-u b b C-u C-y M-y` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| Y06 | `a C-u b b C-u C-y M-y M-y` | `"bb" / 2 / 0` | `"bb" / 2 / 0` | MATCH | MATCH |
| Y07 | `a C-u b b C-u c C-u C-y M-y M-y` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| Y08 | `a C-u b b C-u C-y M-y C-y` | `"aa" / 2 / 0` | `"aa" / 2 / 0` | MATCH | MATCH |
| Y09 | `a C-u b C-u C-y x M-y` | `"bx" / 2 / 1` | `"bx" / 2 / 0` | DIVERGENCE | MATCH |
| Y10 | `a C-u b C-u C-y C-b C-f M-y` | `"b" / 1 / 1` | `"b" / 1 / 0` | DIVERGENCE | MATCH |
| Y11 | `a C-u b b C-u x y C-b C-y M-y` | `"xay" / 2 / 0` | `"xay" / 2 / 0` | MATCH | MATCH |
| Y12 | `a C-u b C-u C-y M-y C-u C-y M-y` | `"b" / 1 / 0` | `"b" / 1 / 0` | MATCH | MATCH |
| Y13 | `a C-u b C-u M-2 C-y` | `"b" / 1 / 0` | `"bb" / 2 / 0` | DIVERGENCE | MATCH |
| Y14 | `a C-u b C-u C-y M-2 M-y` | `"a" / 1 / 0` | `"b" / 1 / 0` | DIVERGENCE | MATCH |
| Y15 | `a C-u b C-u c C-u d C-u e C-u f C-u g C-u h C-u i C-u j C-u k C-u C-y M-y M-y M-y M-y M-y M-y M-y M-y M-y M-y` | `"k" / 1 / 0` | `"k" / 1 / 0` | MATCH | MATCH |
| Y16 | `a C-u RET C-y` | `"a" / 1 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| Y17 | `a C-u b C-u RET C-y M-y` | `"a" / 1 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |

### Region and mark

| ID | Keys | GNU | main | Main verdict | Fixed verdict |
|---|---|---|---|---|---|
| R01 | `a b c C-@ C-a M-k` | `"" / 0 / 0` | `"" / 0 / 0` | MATCH | MATCH |
| R02 | `a b c C-a C-@ C-e M-k C-y` | `"abc" / 3 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| R03 | `a b c C-@ C-a M-k C-y` | `"abc" / 3 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| R04 | `a b c C-b C-@ C-b M-k C-y` | `"abc" / 2 / 0` | `"ac" / 1 / 0` | DIVERGENCE | MATCH |
| R05 | `a b c C-a C-@ C-f M-w C-y` | `"aabc" / 2 / 0` | `"abc" / 1 / 0` | DIVERGENCE | MATCH |
| R06 | `a b c C-@ C-a M-w C-y` | `"abcabc" / 3 / 0` | `"abc" / 0 / 0` | DIVERGENCE | MATCH |
| R07 | `a C-@ M-k` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| R08 | `a C-@ M-w` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| R09 | `a b C-b C-@ C-e M-k C-u C-y` | `"ab" / 2 / 0` | `"a" / 1 / 0` | DIVERGENCE | MATCH |
| R10 | `a b C-b C-@ C-a M-k C-k C-y` | `"ab" / 2 / 0` | `"b" / 1 / 0` | DIVERGENCE | MATCH |
| R11 | `a b C-b C-@ C-e M-w C-k C-y` | `"abb" / 3 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| R12 | `a b C-b C-@ C-a M-w M-d C-y` | `"aab" / 3 / 0` | `"ab" / 2 / 0` | DIVERGENCE | MATCH |
| R13 | `a C-u b C-@ C-a M-k C-y M-y` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| R14 | `a C-u b C-@ C-a M-w C-y M-y` | `"ab" / 1 / 0` | `"ab" / 1 / 0` | MATCH | MATCH |
| R15 | `a C-@ C-a M-k b C-u C-y M-y` | `"a" / 1 / 0` | `"b" / 1 / 0` | DIVERGENCE | MATCH |
| R16 | `a C-@ C-a M-w C-e C-u C-y M-y` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |
| R17 | `a C-@ C-a M-w M-k C-y` | `"aa" / 2 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| R18 | `a b C-b C-@ C-a M-k C-e C-y` | `"ba" / 2 / 0` | `"b" / 1 / 0` | DIVERGENCE | MATCH |
| R19 | `a C-u x C-y C-x,C-x` | `"xa" / 1 / 0` | `"xa" / 2 / 0` | DIVERGENCE | MATCH |
| R20 | `a C-u b C-u x C-y M-y C-x,C-x` | `"xa" / 1 / 0` | `"xa" / 2 / 0` | DIVERGENCE | MATCH |
| R21 | `a b C-b C-k C-a M-k` | `"" / 0 / 0` | `"a" / 0 / 0` | DIVERGENCE | MATCH |
| R22 | `a b C-b C-@ C-e M-k` | `"a" / 1 / 0` | `"a" / 1 / 0` | MATCH | MATCH |

### Boundary, UTF-8 and undo checks

| ID | Keys | GNU | main | Main verdict | Fixed verdict |
|---|---|---|---|---|---|
| B01 | `C-w` | `"" / 0 / 1` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| B02 | `C-u` | `"" / 0 / 1` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| B03 | `C-k` | `"" / 0 / 0` | `"" / 0 / 0` | MATCH | MATCH |
| B04 | `a b C-b C-x,DEL C-k C-y` | `"ab" / 2 / 0` | `"ab" / 2 / 0` | MATCH | MATCH |
| B05 | `a b C-b C-k C-x,DEL C-y` | `"ab" / 2 / 0` | `"ab" / 2 / 0` | MATCH | MATCH |
| B06 | `é SPC 日 C-w C-w C-y` | `"é 日" / 6 / 0` | `"é 日" / 6 / 0` | MATCH | MATCH |
| B07 | `é x C-@ C-a M-k C-y C-x,C-x` | `"éx" / 0 / 0` | `"" / 0 / 0` | DIVERGENCE | MATCH |
| B08 | `a C-u é C-u C-y M-y M-y` | `"é" / 2 / 0` | `"é" / 2 / 0` | MATCH | MATCH |
| B09 | `a SPC b C-a M-d C-_ C-y` | `"aa b" / 2 / 0` | `"aa b" / 1 / 0` | DIVERGENCE | MATCH |
| B10 | `a C-u b C-u C-y C-@ M-y` | `"b" / 1 / 1` | `"b" / 1 / 0` | DIVERGENCE | MATCH |

## Queued input is timing-sensitive

The recorded 12 ms campaign and the 25 ms repeat agreed on every original triple. In an additional 12 ms check using a clean source export, Y10 returned `ba` at point 2 from GNU instead of `b` at point 1. The verdict stayed DIVERGENCE and the ruline result was unchanged. At 25 ms the clean export reproduced every baseline triple, and the branch passed all 86 distinct original and minimized pairs. Timing alone cannot guarantee that a child consumes each key before the next arrives. The replay rejects a changed GNU baseline. On a loaded machine increase `--delay` on both runs.

As a separate control I removed the delay on the **patched** binary and GNU. [typeahead.jsonl](c82-ruline-kill-ring/typeahead.jsonl) contains that run, including deletion-minimized examples. There were **49 MATCH and 24 DIVERGENCE**. Compared with paced input, GNU changed in those 24 cases and patched ruline changed in none. Scheduling can affect that experiment. It remains an open difference for burst input.

- In A07, `a C-u b C-u C-y` yielded `"ba" / 2 / 0` on GNU with queued input and `"b" / 1 / 0` on both paced editors. GNU `text.c::rl_insert` reads ahead, putting the following command into `rl_pending_input`. This can suppress the cleanup in `readline.c:713–716`. Ruline's `src/engine.rs::Reedline::process_input_batch` and `readline-abi/src/live.rs::run_dispatch` preserve the intervening insert as a boundary.
- In R07, `a C-@ M-k` left an empty GNU buffer with queued input and `"a"` on both paced editors. GNU's read-ahead loop can consume the NUL after self-insert and `rl_pending_input == 0` cannot represent a pending NUL. Ruline decodes the NUL as set-mark in `src/edit_mode/emacs.rs::default_emacs_keybindings`. The timing control does not establish a deterministic bulk-input contract.

Each row below was a DIVERGENCE in the zero-delay run. Removing any single command changed the failure signature in that run.

| Original IDs | Minimized keys | GNU | Prototype |
|---|---|---|---|
| A07, Y05, Y06, Y08, Y09, Y10, Y11, Y12, Y13, Y14, Y17, B10 | `a C-u b C-u C-y` | `"ba" / 2 / 0` | `"b" / 1 / 0` |
| Y07 | `b C-u c C-u C-y` | `"cb" / 2 / 0` | `"c" / 1 / 0` |
| Y15 | `j C-u k C-u C-y` | `"kj" / 2 / 0` | `"k" / 1 / 0` |
| R01 | `c C-@ C-a M-k` | `"c" / 0 / 0` | `"" / 0 / 0` |
| R03 | `c C-@ C-a M-k C-y` | `"c" / 0 / 1` | `"c" / 1 / 0` |
| R06 | `c C-@ C-a M-w C-y` | `"c" / 0 / 1` | `"cc" / 1 / 0` |
| R07 | `a C-@ M-k` | `"" / 0 / 0` | `"a" / 1 / 0` |
| R13 | `b C-@ C-a M-k` | `"b" / 0 / 0` | `"" / 0 / 0` |
| R15 | `a C-@ C-a M-k` | `"a" / 0 / 0` | `"" / 0 / 0` |
| R17 | `a C-@ C-a M-w C-y` | `"a" / 0 / 1` | `"aa" / 1 / 0` |
| R20 | `a C-u b C-u x C-y C-x,C-x` | `"xba" / 1 / 0` | `"xb" / 1 / 0` |
| B07 | `x C-@ C-a M-k C-y C-x,C-x` | `"x" / 0 / 1` | `"x" / 0 / 0` |
| B08 | `a C-u é C-u C-y` | `"éa" / 3 / 0` | `"é" / 2 / 0` |

## Reproduction

Run from the repository root on Linux with Cargo, Python, a C compiler, make, curl, tar, sha256sum and libtinfo.so.6. The first build downloads the verified GNU archive unless `GNU_PREFIX` points to an existing static installation. The following uses a clean source export of main, leaving the branch checkout intact. Run builds and campaigns in sequence.

```sh
set -eu
h="$PWD/cloud-reports/c82-ruline-kill-ring"
out="$PWD/target/c82"
"$h/build.sh"
base=$(mktemp -d "$out/base.XXXXXX")
git archive 6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c | tar -x -C "$base"
(cd "$base" && GNU_PREFIX="$out/gnu" "$h/build.sh")
python3 "$h/campaign.py" "$out/before.jsonl" --binary "$base/target/c82/ruline-driver" --shortest
python3 "$h/campaign.py" "$out/after.jsonl" --replay "$out/before.jsonl"
```

For a quick regression check after building, run `python3 "$h/campaign.py" "$out/check.jsonl" --replay "$h/main.jsonl" --delay 0.025`. To repeat the queued-input control use `--delay 0 --minimize` without `--replay`. To inspect one raw capture, for example R02 on main, run the following from the checkout root.

```sh
python3 - <<'PY'
import base64, json
with open("cloud-reports/c82-ruline-kill-ring/main.jsonl") as log:
    row = next(r for r in map(json.loads, log) if r["id"] == "R02")
for side in ("gnu", "ruline"):
    print(side, repr(base64.b64decode(row[side]["pty_b64"])))
PY
```

Run these tests individually in each source tree. The first command returned 101 under the workspace defaults on both builds.

```sh
cargo test --workspace --locked --no-fail-fast -- --test-threads=1
env -u NO_COLOR TERM=xterm cargo test --workspace --locked --no-fail-fast -- --test-threads=1
sh readline-abi/scripts/smoke.sh debug
```
