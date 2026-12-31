# C81 · Interactive undo in ruline

**74 paired Emacs sequences against GNU Readline 8.3.** On unmodified main, 29 matched and 45 diverged. All 74 matched with the prototype. Every baseline divergence has a minimized replay, and all 45 replays passed after the fix. They represent 35 distinct byte strings. This is a fresh, targeted campaign. The original battery's scripts were unavailable, so its cases cannot be identified one for one.

The largest difference was **where undo leaves point**. For `abc C-a C-k C-_`, both editors restored `abc`. Main left point at byte 0 and GNU left it at byte 3. The loss of cursor information can change the next edit. In k16, typing `x` after undo produced `xa b` on main and `ax b` on GNU and the branch.

| Input set | Main MATCH | Main DIVERGENCE | Branch MATCH | Branch DIVERGENCE |
|---|---:|---:|---:|---:|
| [Originals](c81-ruline-undo/cases.txt) | 29 | 45 | 74 | 0 |
| [Minimized replays](c81-ruline-undo/minimized.txt) | 0 | 45 | 45 | 0 |

The baseline was `origin/main` at `6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c`. The tested implementation is `50a4b97e42e0496c461c2aab41dd97eaf855852f` on `codex/c81-ruline-undo`. The harness landed separately in `c2f4f10`.

## What failed and where

Counts use the first failing undo in each original. Each ID belongs to one class. The first column of counts includes all original failures. The second deduplicates their minimized inputs by bytes.

| Cause | Cases | Distinct minima | IDs |
|---|---:|---:|---|
| Point after the inverse edit | 23 | 19 | k03–06, k10–16, y04, m01–05, m07–09, m12–13, m16 |
| Insertion grouping | 9 | 9 | g08–09, g11, g13, y06, y08, y10, r05–06 |
| Silent exhaustion | 6 | 2 | r01–04, r08–09 |
| Yank-pop recorded as one edit | 4 | 2 | y11–14 |
| Empty changes consume undo | 3 | 3 | k17–18, m15 |

At the final observation on main, 21 failures differed only in point, 18 in both text and point, and 6 only in BEL count. Of the 18 text differences, k16 and m16 turned a displaced point into a text difference by typing after undo. That accounts for the 23 cases in the first class.

### Point after the inverse edit

On main, [Editor::run_edit_command and Editor::update_undo_state](../src/core_editor/editor.rs) (lines 139 and 1155 on main) saved whole line snapshots. Motion replaced the current snapshot. `Editor::undo` (1133) cloned the predecessor returned by [EditStack::undo](../src/core_editor/edit_stack.rs) (29), including the pre-command cursor. GNU `undo.c:169 rl_do_undo` removes an insertion at its start and reinserts a deletion at its start, advancing point through the restored bytes. Within a group the first deletion is the last one restored.

* Forward Delete, `C-d`, `C-k` and `M-d` reach `Editor::delete`, `kill_line` and `cut_word_right`. Backward kills usually already start at the correct restoration endpoint, which explains k07–09. Coalescing consecutive kills in the kill ring is independent of the undo entries, as k13–14 show.
* [LineBuffer::change_case_from_point and capitalize_word](../src/core_editor/line_buffer.rs) replace the span to the word end. GNU `text.c:1447 rl_change_case` uses `undo.c:312 rl_modifying` to group deletion and insertion. Even an already uppercase word has a nonempty span (m05). One undo lands at its old end.
* `LineBuffer::swap_graphemes` and `swap_words` correspond to `text.c:1656 rl_transpose_chars` and `1592 rl_transpose_words`. The first deletion ends between the last two characters for an end-of-line `C-t` and at the second word's end for `M-t` in m12.
* `LineBuffer::delete_horizontal_space` used a range clear that left the old cursor in place. A separate pre-undo probe of m13 and m14 found `"ab"@1` on GNU and `"ab"@2` on main. The branch uses `clear_range_safe` and produced `"ab"@1`. The m13 minimum starts with a single space and both sides agree before undo.

### Insertion grouping

[UndoBehavior::create_undo_point_after](../src/enums.rs) and `Editor::update_undo_state` tracked consecutive `InsertChar` commands and a character count. Motion and undo closed the run, while `Editor::yank` always received its own snapshot. GNU `text.c:86 rl_insert_text` tests the exposed insert entry. A single incoming **byte** extends it only at the entry's end and while its span is shorter than 20 bytes. This explains g08–09 after motion, r05–06 after undo, g11–13 with multibyte input, and the asymmetric single-byte and longer yanks in y06–10. The controls g03–05 test the exact cap.

### Exhaustion, yank-pop and empty spans

* **Exhaustion.** Main's `EditStack::undo` returned the current entry at the floor. `Editor::undo` reported success and [Reedline::apply_edit_commands](../src/engine.rs) had no per-key bell count. GNU `undo.c:351 rl_undo_command` calls `rl_ding` on exhaustion. In r03 it rang twice. The branch counts exhausted requests even within a successful batch and [Painter::ring_bell](../src/painting/painter.rs) emits BEL on interactive dispatch. Programmatic `run_edit_commands` stays silent.
* **Yank-pop.** `Editor::yank_pop` (1981 on main) cleared the old slot's text, rotated the ring and inserted its replacement before recording one snapshot. GNU `kill.c:528 rl_yank_pop` deletes and calls `rl_yank` without a group. Undo first removes the replacement, then restores the preceding yank, even for a one-slot ring. The branch records the intervening deletion.
* **Empty spans.** `Editor::run_edit_command` recorded a new point for a zero-width `kill_line`, `cut_word_right` or end-of-line case conversion. GNU `kill.c:243 rl_kill_line`, `rl_kill_word` and `rl_modifying` leave the prior edit available. The prototype checks the edited span, since checking only for equal text would break m05.

## Prototype and scope

[readline-abi/src/interactive.rs](../readline-abi/src/interactive.rs) calls [live::abi_editor](../readline-abi/src/live.rs). Pristine bindings pass through `AbiEditMode::route` to the native Emacs editor. The standalone ABI undo list in `readline-abi/src/undo.rs` does not own these keystrokes.

The branch enables `Reedline::with_readline_undo(true)` in `abi_editor`. Native Rust callers can opt in with the same builder. The native default retains its existing snapshot contract, explicitly tested by [chain_undo_walks_back_step_by_step](../src/engine/repl_chains.rs) after a forward word kill. An unconfigured Rust editor therefore still uses its previous undo grouping and cursor policy. The horizontal-space range correction is shared. No existing tests were changed or disabled.

`Editor::record_readline_edit` attaches an inverse cursor or insertion range to each `EditSnapshot`. `record_readline_insert` can extend the exposed range after movement or undo. `restore_undo` uses the change just moved onto the redo side, so the saved forward state remains available to redo. The metadata travels with per-line history stacks. At `cbc0759` the cursor and empty-span changes alone passed 26 of the 45 minimized replays, including all 23 in the largest class. The remaining changes in `50a4b97` brought that to 45.

The campaign covers default Emacs key bindings on a fresh line, including both undo spellings. It does not establish parity for vi, active selections, macros, application-rebound editing commands, callback mode, or arbitrary terminal input batching. Selection edits retain the snapshot fallback. The implementation still stores full line snapshots.

## Measurement and minimization

The reference is the standalone GNU Readline 8.3 source archive from [Debian's upstream-source mirror](https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz), built with `./configure --disable-shared`. No shell line editor was used. The system library was 8.2 and Python reported EditLine. Both probes used [driver.c](c81-ruline-undo/driver.c) with the repository's common C declarations. [build.sh](c81-ruline-undo/build.sh) links explicit static archives to keep the two implementations separate despite the common ABI name and version string. The GNU probe was identical across builds.

[run.py](c81-ruline-undo/run.py) creates a new controlling PTY and process for each side and case. Geometry is 24 rows by 100 columns with `TERM=xterm-256color`, `LC_ALL=C.UTF-8`, `INPUTRC=/dev/null` and `HOME=/nonexistent`. It waits for the prompt, answers cursor position requests, sends one logical key per write, allows a 2 ms quiet interval and waits for printable echo. Meta keys and terminal sequences travel together. Printable runs are typed character by character.

After the script, a private `C-]` binding samples the live buffer and byte point. Enter accepts the line. The driver rejects any disagreement between that snapshot and the accepted line and reports through a separate pipe. Both editors' stdout and stderr are captured together on the PTY. A driver error or timeout aborts the run.

**MATCH** requires equal accepted UTF-8 text, zero-based byte point before acceptance, and number of emitted `0x07` bytes. Any difference is **DIVERGENCE**. GNU and ruline use different redisplay protocols. All 74 original pairs had different raw streams even after the fix. Each JSONL record retains the exact input as `keys_hex` (excluding the probe and Enter) and each side's full output as base64 in `wire64`. Repeating both complete sets on both builds reproduced every semantic observation. Ruline emitted a different number of repaint frames on the branch repeat of m11 and m16.

[minimize.py](c81-ruline-undo/minimize.py) stops at the first divergent undo prefix, deletes one logical key or Unicode character at a time to a fixed point, then searches shorter subsequences of that reduction in increasing length. Candidates must end in undo, agree immediately before that undo, and preserve the direction of the point difference, extra buffer prefix relation or missing bell. It excludes `C-d` at an empty line because it ends input. The minima are deletion-minimal under that predicate. Equivalent scripts can have different literal letters. Repeated undo and follow-up typing are also tested in full to avoid losing context through reduction.

## Regression check

The suite counts sum Cargo's unit, integration and documentation test summaries for the workspace. Each cell gives **passed / failed / ignored**. [Suite evidence](c81-ruline-undo/suite.txt) includes target summaries, the names of the 12 added tests and the failure set. No new failures occurred.

| Environment | Main | Branch |
|---|---:|---:|
| Default features, `TERM=xterm-256color`, `NO_COLOR` unset | 2,795 / 0 / 7 | 2,807 / 0 / 7 |
| All features, same terminal | 2,826 / 0 / 7 | 2,838 / 0 / 7 |
| Default features, inherited `TERM=dumb`, `NO_COLOR=1` | 2,785 / 10 / 7 | 2,797 / 10 / 7 |

The inherited environment produced the same 10 failures by name in hint coloring, palette and terminal resize/position tests. Both builds passed the C smoke test and symbol audit and matched all 567 lines of the existing C conformance probe against the same GNU 8.3 build. Branch formatting and Clippy passed. Cargo warned about the pre-existing redundant homepage field. Tools included rustc 1.101.0, Python 3.12.14 and GCC 14.2.0 on Debian 13.

## Reproduction

Run from the branch checkout root on Linux with Cargo on PATH, Python 3.11 or later and `libtinfo.so.6`. To audit the committed evidence offline, run `python3 -B cloud-reports/c81-ruline-undo/audit.py`. It checks case coverage, byte point validity, decoded wire bell counts, verdicts, stable GNU observations and the mapping from failures to passing minima.

The [main](c81-ruline-undo/main.jsonl), [main minima](c81-ruline-undo/main-min.jsonl), [fixed](c81-ruline-undo/fixed.jsonl) and [fixed minima](c81-ruline-undo/fixed-min.jsonl) files are independent runs. For a fresh run, the following keeps build products and new captures outside the tracked report. The archive of the baseline uses the same probe from this branch.

```sh
set -eu
h="$PWD/cloud-reports/c81-ruline-undo"
w=$(mktemp -d)
mkdir "$w/base"
git archive 6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c | tar -x -C "$w/base"
(
  cd "$w"
  curl -fsSLO https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz
  echo 'fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc  readline_8.3.orig.tar.gz' | sha256sum -c -
  tar xzf readline_8.3.orig.tar.gz
  cd readline-8.3
  ./configure --disable-shared
  make -j4 libreadline.a libhistory.a
)
mkdir -p "$w/local/include" "$w/local/pkgconfig"
ln -s "$w/readline-8.3" "$w/local/include/readline"
cat > "$w/local/pkgconfig/readline.pc" <<PC
Name: Readline
Description: GNU Readline
Version: 8.3
Libs: -L$w/readline-8.3 -lreadline -lhistory -l:libtinfo.so.6
Cflags: -I$w/local/include
PC
gnu="$w/readline-8.3/libreadline.a"
(cd "$w/base" && "$h/build.sh" "$gnu" "$w/main")
"$h/build.sh" "$gnu" "$w/fixed"
python3 "$h/run.py" "$w/main" > "$w/main.jsonl"
python3 -B "$h/minimize.py" "$w/main" > "$w/minimized.txt"
cmp "$h/minimized.txt" "$w/minimized.txt"
python3 "$h/run.py" "$w/main" "$w/minimized.txt" > "$w/main-min.jsonl"
python3 "$h/run.py" "$w/fixed" --check > "$w/fixed.jsonl"
python3 "$h/run.py" "$w/fixed" "$w/minimized.txt" --check > "$w/fixed-min.jsonl"
python3 -B "$h/audit.py" "$w"
```

Run the suite commands independently in each source tree. The inherited terminal run returned exit code 101 on both. For the C conformance script, a local `readline.pc` pointed to the archive's headers and static libraries, with `-l:libtinfo.so.6` following `-lreadline -lhistory`.

```sh
env -u NO_COLOR TERM=xterm-256color cargo test --locked --workspace --no-fail-fast -- --test-threads=1
env -u NO_COLOR TERM=xterm-256color cargo test --locked --workspace --all-features --no-fail-fast -- --test-threads=1
env TERM=dumb NO_COLOR=1 cargo test --locked --workspace --no-fail-fast -- --test-threads=1
sh readline-abi/scripts/smoke.sh debug
PKG_CONFIG_PATH="$w/local/pkgconfig" sh readline-abi/tests/conformance/run.sh
```

## Original case ledger

Each observation reads `"buffer"@point/bells`. A space between tokens separates commands. `SP` types a space, `BS` is byte `7f`, `Del` is `ESC [ 3 ~`, `M-` prefixes ESC, `C-_` is `1f`, and `C-xC-u` sends `18 15`. The groups are insertion granularity (g), kills and deletes (k), yanks (y), repeated undo (r) and modifications (m). The ledger uses the same GNU column for both comparisons because the oracle returned identical observations.

| ID | Keys | GNU 8.3 | Main | Main verdict | Branch | Branch verdict |
|---|---|---|---|---|---|---|
| g01 | `abc C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g02 | `ab SP cd C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g03 | `abcdefghijklmnopqrst C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g04 | `abcdefghijklmnopqrstu C-_` | `"abcdefghijklmnopqrst"@20/0` | `"abcdefghijklmnopqrst"@20/0` | MATCH | `"abcdefghijklmnopqrst"@20/0` | MATCH |
| g05 | `abcdefghijklmnopqrstu C-_ C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g06 | `ab C-b x C-_` | `"ab"@1/0` | `"ab"@1/0` | MATCH | `"ab"@1/0` | MATCH |
| g07 | `ab C-b x C-_ C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g08 | `abc C-b C-f xy C-_` | `""@0/0` | `"abc"@3/0` | DIVERGENCE | `""@0/0` | MATCH |
| g09 | `abc C-a C-e d C-_` | `""@0/0` | `"abc"@3/0` | DIVERGENCE | `""@0/0` | MATCH |
| g10 | `abc C-e d C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g11 | `abé C-_` | `"ab"@2/0` | `""@0/0` | DIVERGENCE | `"ab"@2/0` | MATCH |
| g12 | `éa C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g13 | `aé🙂 C-_` | `"aé"@3/0` | `""@0/0` | DIVERGENCE | `"aé"@3/0` | MATCH |
| g14 | `abcdefghijklmnopqrstu C-_ x C-_` | `"abcdefghijklmnopqrst"@20/0` | `"abcdefghijklmnopqrst"@20/0` | MATCH | `"abcdefghijklmnopqrst"@20/0` | MATCH |
| g15 | `abc C-b C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| g16 | `hello C-xC-u` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| k01 | `abc BS BS C-_` | `"ab"@2/0` | `"ab"@2/0` | MATCH | `"ab"@2/0` | MATCH |
| k02 | `abc BS BS C-_ C-_` | `"abc"@3/0` | `"abc"@3/0` | MATCH | `"abc"@3/0` | MATCH |
| k03 | `abc C-a Del C-_` | `"abc"@1/0` | `"abc"@0/0` | DIVERGENCE | `"abc"@1/0` | MATCH |
| k04 | `abc C-a Del Del C-_` | `"bc"@1/0` | `"bc"@0/0` | DIVERGENCE | `"bc"@1/0` | MATCH |
| k05 | `abc C-a Del Del C-_ C-_` | `"abc"@1/0` | `"abc"@0/0` | DIVERGENCE | `"abc"@1/0` | MATCH |
| k06 | `ab C-b C-d C-_` | `"ab"@2/0` | `"ab"@1/0` | DIVERGENCE | `"ab"@2/0` | MATCH |
| k07 | `abc C-u C-_` | `"abc"@3/0` | `"abc"@3/0` | MATCH | `"abc"@3/0` | MATCH |
| k08 | `one SP two C-w C-_` | `"one two"@7/0` | `"one two"@7/0` | MATCH | `"one two"@7/0` | MATCH |
| k09 | `abc SP def M-BS C-_` | `"abc def"@7/0` | `"abc def"@7/0` | MATCH | `"abc def"@7/0` | MATCH |
| k10 | `abc C-a C-k C-_` | `"abc"@3/0` | `"abc"@0/0` | DIVERGENCE | `"abc"@3/0` | MATCH |
| k11 | `abc C-b C-k C-_` | `"abc"@3/0` | `"abc"@2/0` | DIVERGENCE | `"abc"@3/0` | MATCH |
| k12 | `one SP two C-a M-d C-_` | `"one two"@3/0` | `"one two"@0/0` | DIVERGENCE | `"one two"@3/0` | MATCH |
| k13 | `one SP two C-a M-d M-d C-_` | `" two"@4/0` | `" two"@0/0` | DIVERGENCE | `" two"@4/0` | MATCH |
| k14 | `one SP two C-a M-d M-d C-_ C-_` | `"one two"@3/0` | `"one two"@0/0` | DIVERGENCE | `"one two"@3/0` | MATCH |
| k15 | `abé C-b C-k C-_` | `"abé"@4/0` | `"abé"@2/0` | DIVERGENCE | `"abé"@4/0` | MATCH |
| k16 | `a SP b C-a M-d C-_ x` | `"ax b"@2/0` | `"xa b"@1/0` | DIVERGENCE | `"ax b"@2/0` | MATCH |
| k17 | `abc C-k C-_` | `""@0/0` | `"abc"@3/0` | DIVERGENCE | `""@0/0` | MATCH |
| k18 | `abc M-d C-_` | `""@0/0` | `"abc"@3/0` | DIVERGENCE | `""@0/0` | MATCH |
| y01 | `abc C-u C-y C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| y02 | `abc C-u C-y C-_ C-_` | `"abc"@3/0` | `"abc"@3/0` | MATCH | `"abc"@3/0` | MATCH |
| y03 | `ab C-u C-y C-_ C-_ C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| y04 | `hello SP world C-a M-d C-y C-_ C-_` | `"hello world"@5/0` | `"hello world"@0/0` | DIVERGENCE | `"hello world"@5/0` | MATCH |
| y05 | `abc C-b C-k C-y C-_` | `"ab"@2/0` | `"ab"@2/0` | MATCH | `"ab"@2/0` | MATCH |
| y06 | `a C-u C-y C-y C-_` | `""@0/0` | `"a"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y07 | `ab C-u C-y C-y C-_` | `"ab"@2/0` | `"ab"@2/0` | MATCH | `"ab"@2/0` | MATCH |
| y08 | `a C-u x C-y C-_` | `""@0/0` | `"x"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y09 | `ab C-u x C-y C-_` | `"x"@1/0` | `"x"@1/0` | MATCH | `"x"@1/0` | MATCH |
| y10 | `ab C-u C-y xy C-_` | `""@0/0` | `"ab"@2/0` | DIVERGENCE | `""@0/0` | MATCH |
| y11 | `a C-u C-y M-y C-_` | `""@0/0` | `"a"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y12 | `a C-u b C-u C-y M-y C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y13 | `a C-u b C-u C-y M-y C-_ C-_` | `"b"@1/0` | `""@0/0` | DIVERGENCE | `"b"@1/0` | MATCH |
| y14 | `a C-u b C-u C-y M-y C-_ C-_ C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| r01 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r02 | `abc C-_ C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r03 | `abc C-_ C-_ C-_` | `""@0/2` | `""@0/0` | DIVERGENCE | `""@0/2` | MATCH |
| r04 | `abc C-xC-u C-xC-u` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r05 | `ab C-u C-_ c C-_` | `""@0/0` | `"ab"@2/0` | DIVERGENCE | `""@0/0` | MATCH |
| r06 | `ab BS C-_ c C-_` | `""@0/0` | `"ab"@2/0` | DIVERGENCE | `""@0/0` | MATCH |
| r07 | `ab C-a x C-_ y C-_` | `"ab"@0/0` | `"ab"@0/0` | MATCH | `"ab"@0/0` | MATCH |
| r08 | `abc BS C-_ C-_ C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r09 | `abc BS M-r C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r10 | `abc BS M-2 C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| m01 | `abc C-a M-u C-_` | `"abc"@3/0` | `"abc"@0/0` | DIVERGENCE | `"abc"@3/0` | MATCH |
| m02 | `ABC C-a M-l C-_` | `"ABC"@3/0` | `"ABC"@0/0` | DIVERGENCE | `"ABC"@3/0` | MATCH |
| m03 | `aBC C-a M-c C-_` | `"aBC"@3/0` | `"aBC"@0/0` | DIVERGENCE | `"aBC"@3/0` | MATCH |
| m04 | `abc C-b M-u C-_` | `"abc"@3/0` | `"abc"@2/0` | DIVERGENCE | `"abc"@3/0` | MATCH |
| m05 | `ABC C-a M-u C-_` | `"ABC"@3/0` | `"ABC"@0/0` | DIVERGENCE | `"ABC"@3/0` | MATCH |
| m06 | `abc C-a M-u C-_ C-_` | `""@0/0` | `""@0/0` | MATCH | `""@0/0` | MATCH |
| m07 | `one SP two C-a M-u M-u C-_` | `"ONE two"@7/0` | `"ONE two"@3/0` | DIVERGENCE | `"ONE two"@7/0` | MATCH |
| m08 | `one SP two C-a M-u M-u C-_ C-_` | `"one two"@3/0` | `"one two"@0/0` | DIVERGENCE | `"one two"@3/0` | MATCH |
| m09 | `ab C-t C-_` | `"ab"@1/0` | `"ab"@2/0` | DIVERGENCE | `"ab"@1/0` | MATCH |
| m10 | `abc C-b C-t C-_` | `"abc"@2/0` | `"abc"@2/0` | MATCH | `"abc"@2/0` | MATCH |
| m11 | `ab SP cd M-t C-_` | `"ab cd"@5/0` | `"ab cd"@5/0` | MATCH | `"ab cd"@5/0` | MATCH |
| m12 | `ab SP cd M-b M-t C-_` | `"ab cd"@5/0` | `"ab cd"@3/0` | DIVERGENCE | `"ab cd"@5/0` | MATCH |
| m13 | `a SP SP b C-b C-b M-\ C-_` | `"a  b"@3/0` | `"a  b"@2/0` | DIVERGENCE | `"a  b"@3/0` | MATCH |
| m14 | `a SP SP b C-b M-\ C-_` | `"a  b"@3/0` | `"a  b"@3/0` | MATCH | `"a  b"@3/0` | MATCH |
| m15 | `ab M-u C-_` | `""@0/0` | `"ab"@2/0` | DIVERGENCE | `""@0/0` | MATCH |
| m16 | `ab C-a M-u C-_ x` | `"abx"@3/0` | `"xab"@1/0` | DIVERGENCE | `"abx"@3/0` | MATCH |

## Minimized case ledger

IDs refer back to the originals. Repeated rows show where different failures reduce to the same keystrokes. In particular, y13 and y14 already disagree at the first undo after yank-pop. The full scripts above retain the second and third undos.

| ID | Keys | GNU 8.3 | Main | Main verdict | Branch | Branch verdict |
|---|---|---|---|---|---|---|
| g08 | `c C-b C-f y C-_` | `""@0/0` | `"c"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| g09 | `c C-a C-e d C-_` | `""@0/0` | `"c"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| g11 | `b é C-_` | `"b"@1/0` | `""@0/0` | DIVERGENCE | `"b"@1/0` | MATCH |
| g13 | `é 🙂 C-_` | `"é"@2/0` | `""@0/0` | DIVERGENCE | `"é"@2/0` | MATCH |
| k03 | `c C-a Del C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| k04 | `c C-a Del C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| k05 | `c C-a Del C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| k06 | `b C-b C-d C-_` | `"b"@1/0` | `"b"@0/0` | DIVERGENCE | `"b"@1/0` | MATCH |
| k10 | `c C-a C-k C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| k11 | `c C-b C-k C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| k12 | `o C-a M-d C-_` | `"o"@1/0` | `"o"@0/0` | DIVERGENCE | `"o"@1/0` | MATCH |
| k13 | `SP C-a M-d C-_` | `" "@1/0` | `" "@0/0` | DIVERGENCE | `" "@1/0` | MATCH |
| k14 | `SP C-a M-d C-_` | `" "@1/0` | `" "@0/0` | DIVERGENCE | `" "@1/0` | MATCH |
| k15 | `é C-b C-k C-_` | `"é"@2/0` | `"é"@0/0` | DIVERGENCE | `"é"@2/0` | MATCH |
| k16 | `b C-a M-d C-_` | `"b"@1/0` | `"b"@0/0` | DIVERGENCE | `"b"@1/0` | MATCH |
| k17 | `c C-k C-_` | `""@0/0` | `"c"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| k18 | `c M-d C-_` | `""@0/0` | `"c"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y04 | `d C-a M-d C-_` | `"d"@1/0` | `"d"@0/0` | DIVERGENCE | `"d"@1/0` | MATCH |
| y06 | `a C-u C-y C-y C-_` | `""@0/0` | `"a"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y08 | `a C-u x C-y C-_` | `""@0/0` | `"x"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y10 | `b C-u C-y y C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y11 | `a C-u C-y M-y C-_` | `""@0/0` | `"a"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y12 | `b C-u C-y M-y C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y13 | `b C-u C-y M-y C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| y14 | `b C-u C-y M-y C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| r01 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r02 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r03 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r04 | `C-xC-u` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r05 | `b C-u C-_ c C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| r06 | `b BS C-_ c C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| r08 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| r09 | `C-_` | `""@0/1` | `""@0/0` | DIVERGENCE | `""@0/1` | MATCH |
| m01 | `c C-a M-u C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| m02 | `C C-a M-l C-_` | `"C"@1/0` | `"C"@0/0` | DIVERGENCE | `"C"@1/0` | MATCH |
| m03 | `C C-a M-c C-_` | `"C"@1/0` | `"C"@0/0` | DIVERGENCE | `"C"@1/0` | MATCH |
| m04 | `c C-b M-u C-_` | `"c"@1/0` | `"c"@0/0` | DIVERGENCE | `"c"@1/0` | MATCH |
| m05 | `C C-a M-u C-_` | `"C"@1/0` | `"C"@0/0` | DIVERGENCE | `"C"@1/0` | MATCH |
| m07 | `SP C-a M-u C-_` | `" "@1/0` | `" "@0/0` | DIVERGENCE | `" "@1/0` | MATCH |
| m08 | `SP C-a M-u C-_` | `" "@1/0` | `" "@0/0` | DIVERGENCE | `" "@1/0` | MATCH |
| m09 | `a b C-t C-_` | `"ab"@1/0` | `"ab"@2/0` | DIVERGENCE | `"ab"@1/0` | MATCH |
| m12 | `b SP d M-b M-t C-_` | `"b d"@3/0` | `"b d"@2/0` | DIVERGENCE | `"b d"@3/0` | MATCH |
| m13 | `SP C-b M-\ C-_` | `" "@1/0` | `" "@0/0` | DIVERGENCE | `" "@1/0` | MATCH |
| m15 | `b M-u C-_` | `""@0/0` | `"b"@1/0` | DIVERGENCE | `""@0/0` | MATCH |
| m16 | `b C-a M-u C-_` | `"b"@1/0` | `"b"@0/0` | DIVERGENCE | `"b"@1/0` | MATCH |
