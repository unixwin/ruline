# Emacs case changes and transposition in ruline

**All 80 paired keystroke scripts match GNU Readline 8.3 after the patch.** On unmodified `main`, 33 matched and 47 diverged. All 47 reduced replays switched from DIVERGENCE to MATCH. Two additional runs reproduced every saved buffer, byte position and bell count on both builds. The existing suite gained no failures.

The largest class (18 rows) came from repeating an edit for each unit of a numeric argument. With point after `a` in `a b c d`, GNU's `M-2 M-t` exchanges the endpoints and produces `c b a d`. Pressing `M-t M-t` instead produces `b c a d`. Main produced the latter for both scripts. The fix gives each counted edit one signed distance and one undo group.

| Comparison | Rows | MATCH | DIVERGENCE |
|---|---:|---:|---:|
| [Main](transpose/main.json) | 80 | 33 | 47 |
| [Patched](transpose/fixed.json) | 80 | 80 | 0 |
| [Main, reduced](transpose/main-min.json) | 47 | 0 | 47 |
| [Patched, reduced](transpose/fixed-min.json) | 47 | 47 | 0 |

The original campaign's scripts were unavailable. This is an independent matrix, including negative and multi-digit arguments, uppercase Meta spellings, UTF-8 and undo follow-ups. Its row counts describe this corpus only. Of the 47 failures, 35 had different buffers, 29 different points and 11 different bell counts. These sets overlap. Comparing only accepted strings would miss 12 failures.

## What ran

- The base was [`6ac3769`](https://github.com/unixwin/ruline/commit/6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c) from `origin/main`. The tested code is [`87ed44a`](https://github.com/unixwin/ruline/commit/87ed44ad5f1b8cb64890a72cfa74551aac66d86b) on `codex/c83-ruline-case/transpose`.
- I built the [GNU Readline 8.3 upstream archive](https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz) locally. Its SHA-256 was `fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc`. The GNU test binary reported `8.3` and `0x803`. No shell line editor was used as an oracle.
- [build.sh](transpose/build.sh) links the same [C driver](transpose/driver.c) to each explicit static archive. This matters because ruline advertises the same ABI version as GNU. I checked the binaries with `ldd` and neither loads a shared Readline. Each capture file lists probe hashes in GNU, ruline order and the result of each `rl_named_function` lookup.
- Both libraries expose `upcase-word`, `downcase-word` and `capitalize-word`. Neither registers `upcase-line`, `downcase-line` or `capitalize-line`. The `line-*` scripts change the whole line from its start with sufficient counts or repeated word commands. `back-line` covers the reverse direction. In this Emacs map `C-u` discards text and `C-x C-u` is undo.
- Runs used Linux x86-64, Python 3.12.14, GCC 14.2.0 and rustc 1.101.0. [run.py](transpose/run.py) starts a fresh process and 24 × 100 PTY per side, with `LC_ALL=C.UTF-8`, `TERM=xterm`, `INPUTRC=/dev/null` and `HOME=/nonexistent`. It answers cursor queries, waits for `probe> `, and sends identical serialized keystrokes as typeahead. Setup uses literal text plus `C-b`, or `C-a` followed by `C-f` steps when shorter. The simple setup assumes a single motion per input character, as in these fixtures.
- The only probe binding is `C-]`. It records the live `rl_line_buffer` and `rl_point` over a separate file descriptor before Enter. The driver checks `rl_end` and point bounds, and the harness rejects a missing snapshot or an accepted string that differs from the snapshot. This avoids reading the end-of-line point that ruline publishes on return. Keys under test go through blocking `readline()` and the real keymaps.
- `input_hex` includes setup and the `1d 0d` snapshot and accept suffix. `wire_hex` stores the complete PTY output, including prompt, redisplay, BEL and tear-down. MATCH requires equal accepted UTF-8 text, zero-based byte point and count of `07` bytes. For these prompts and inputs there are no embedded BELs. Display bytes differ on all 80 original pairs even after the fix, since the editors paint differently. The verdict measures editing behavior and bells. It makes no claim of identical repaint sequences.

## Failure classes and fixes

Default bindings pass through [interactive.rs](../../readline-abi/src/interactive.rs) `readline` and [live.rs](../../readline-abi/src/live.rs) `abi_editor` and `AbiEditMode::route` to native Emacs editing. The similarly named standalone C functions in `readline-abi/src/editing.rs` do not run these default keys. The probe used the native route in both builds. Source line numbers below refer to the base.

Each failing full row has one primary cause in the tables. A plain digit or a nested Meta digit takes precedence when the prefix itself misparses. Counted undo rows with a partially undone buffer belong to dispatch. An invalid initial transpose belongs to the edge check even with a count.

| Class | Rows | Source on main | Observed behavior and change |
|---|---:|---|---|
| D · signed dispatch | 18 | [engine.rs](../../src/engine.rs) `Reedline::handle_event` (3165, 3220), [editor.rs](../../src/core_editor/editor.rs) `Editor::run_edit_command` (382–388) | `count.unsigned_abs()` repeated the forward edit. Negative case commands need the left span ending at point. Counted word swaps exchange distant endpoints once. Counted char drags clamp, and a nonzero count at EOL swaps just once. `counted_edit` now sends a single signed count down the edit path. |
| P · prefix parsing | 10 | [engine.rs](../../src/engine.rs) `process_input_batch` (2552, 2878, 2940), `arg_digit` (2328), `with_arg` | A plain digit spent the pending argument on self-insertion. A second ESC after bare minus also lost the explicit leading one. The parser now consumes continuation digits and preserves the extra decimal place for counted edits. Compare `M-- 2` with `M-- M-2`. The latter reaches 12 words back on the 13-word `back-long` line. |
| C · character edges | 5 | [line_buffer.rs](../../src/core_editor/line_buffer.rs) `LineBuffer::swap_graphemes` (892), [editor.rs](../../src/core_editor/editor.rs) `run_edit_command` | At column zero the generic swap moved right first. With one character it could move point even without a pair. Emacs `transpose_chars` checks point and byte length before moving. A lone ASCII character at EOL rings once. A lone `é` at EOL stays at byte 2 silently. The generic swap retains its original start-of-buffer behavior. |
| W · rejected word swaps | 5 | [line_buffer.rs](../../src/core_editor/line_buffer.rs) `swap_words` (845), [engine.rs](../../src/engine.rs) `apply_edit_commands` (5464) | Overlapping spans restored point silently. The new swap reports rejection, the engine counts each rejection inside the batch, and [painter.rs](../../src/painting/painter.rs) `ring_bell` emits one BEL each. This also handles C-t rejections. Two separate bad M-t keys ring twice. |
| M · shifted Meta | 4 | [emacs.rs](../../src/edit_mode/emacs.rs) `Emacs::single_key_event` (471) | The parser lowercased the letter but kept Shift in the lookup. After trying an explicit shifted binding, Alt+Shift ASCII letters now fall back to Alt+lowercase. |
| U · undo landing | 5 | [editor.rs](../../src/core_editor/editor.rs) `run_edit_command` (139), `undo` (1133), `update_undo_state` (1155) | Undo restored the original caret regardless of which span was reinserted. The editor now records the restored span's right endpoint for case and word swaps, and the dragged character's original end for C-t. Empty case spans no longer consume the next undo. |

The count-aware word motions share [word.rs](../../src/core_editor/word.rs) `locate_alphabetic_word`. The nth boundary is selected in a single scan per motion with edge clamping. [line_buffer.rs](../../src/core_editor/line_buffer.rs) `change_case` uses the original span for undo and the replacement length for its live point. `transpose_words` walks forward by the count, back over one word, then back by the count to find the first word. `transpose_chars` keeps the existing grapheme unit. A negative C-t in the interior leaves the text and point alone in these runs. A negative M-t rejects the exchange and rings once.

This prototype covers the five native Emacs commands and their measured follow-ups. Other commands retain the engine's repetition fallback, including the existing self-insert semantics for Meta digits after minus. The patch does not attempt general Unicode equivalence between Rust grapheme operations and locale-specific GNU character handling, or cover custom ABI callbacks and other editing modes.

## Suite comparison

I ran `cargo test --locked --workspace --all-features --no-fail-fast` on both revisions, including integration tests and doctests. The [suite totals and failure names](transpose/suite.json) come from the Cargo summaries and individual failed test lines. The sorted failure sets were identical within each environment. No existing assertions were removed or weakened.

| Environment | Revision | Passed | Failed | Ignored |
|---|---|---:|---:|---:|
| Inherited `TERM=dumb`, `NO_COLOR=1` | main | 2816 | 10 | 7 |
| Inherited `TERM=dumb`, `NO_COLOR=1` | patched | 2839 | 10 | 7 |
| `TERM=xterm`, `NO_COLOR` unset | main | 2826 | 0 | 7 |
| `TERM=xterm`, `NO_COLOR` unset | patched | 2849 | 0 | 7 |

The ten inherited failures concern hint coloring, palette selection, prompt resizing and cursor geometry. Both inherited runs exited 101. Both xterm runs exited 0. The patch adds 23 Rust test instances. On both builds `readline-abi/scripts/smoke.sh debug` passed the ABI smoke and symbol audit, and `readline-abi/tests/conformance/run.sh` matched all 567 GNU lines using the local oracle. The patched tree also passed `cargo fmt --all -- --check` and `cargo clippy --locked --workspace --all-features --all-targets -- -D warnings`.

## Reproduction

Start at the patched checkout root. These commands use separate target directories for the pinned base and the branch. The GNU build needs a C compiler, make, GNU Readline's source and the system terminfo library. The PTY runner uses Python's standard library.

```sh
set -eu
root=$PWD
d=$root/cloud-reports/c83-ruline-case/transpose
s=$(mktemp -d)
git worktree add --detach "$s/main" 6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c
(
  cd "$s"
  curl -fsSLO https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz
  echo 'fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc  readline_8.3.orig.tar.gz' | sha256sum -c -
  tar -xzf readline_8.3.orig.tar.gz
  cd readline-8.3
  ./configure --disable-shared --prefix="$s/gnu"
  make -j4
  make install
)
(cd "$s/main" && "$d/build.sh" "$s/gnu" "$s/base")
"$d/build.sh" "$s/gnu" "$s/patched"
g=$s/base/gnu-probe
b=$s/base/ruline-probe
f=$s/patched/ruline-probe
python3 "$d/run.py" "$g" "$b" "$s/main.json"
python3 -B "$d/minimize.py" "$g" "$b" "$s/minimized.json"
cmp "$s/minimized.json" "$d/minimized.json"
python3 "$d/run.py" "$g" "$b" "$s/main-min.json" --cases "$s/minimized.json"
python3 "$d/run.py" "$g" "$f" "$s/fixed.json" --check
python3 "$d/run.py" "$g" "$f" "$s/fixed-min.json" --cases "$s/minimized.json" --check
python3 -B "$d/verify.py" --replay "$g" "$b" "$f"
```

Run [verify.py](transpose/verify.py) without arguments to check the saved artifacts offline. Use `env -u NO_COLOR TERM=xterm` before the Cargo command for the second suite environment. The separate repository conformance script uses pkg-config. For this static GNU build I set `PKG_CONFIG_PATH` to the local GNU `lib/pkgconfig`, supplied its missing private `termcap` entry with `Libs: -l:libtinfo.so.6`, and added `-l:libtinfo.so.6` after `-lreadline` in that local `readline.pc`. The paired harness links the archives directly and needs no pkg-config setup.

## All paired cases

[Cases](transpose/cases.json) use a vertical bar for point. Here `¦` marks the setup point, `·` denotes one space, and `∅` denotes an empty result. The result format is `buffer @byte-point +BELs`. Each MATCH in the last column means the patched triple equals the shown GNU triple. `M-` sends ESC followed by the indicated character, `C-` sends the control byte, and a bare digit is literal. `C-_` is undo.

| ID | Setup | Keys | GNU 8.3 | Main | Main verdict | Class | Patched |
|---|---|---|---|---|---|---|---|
| `up-start` | `¦foo·Bar` | `M-u` | `FOO·Bar @3 +0` | `FOO·Bar @3 +0` | MATCH | — | MATCH |
| `down-tail` | `FO¦O·BAR` | `M-l` | `FOo·BAR @3 +0` | `FOo·BAR @3 +0` | MATCH | — | MATCH |
| `cap-tail` | `fi¦SH·sOUp` | `M-c` | `fiSh·sOUp @4 +0` | `fiSh·sOUp @4 +0` | MATCH | — | MATCH |
| `up-gap` | `one¦_two.three` | `M-u` | `one_TWO.three @7 +0` | `one_TWO.three @7 +0` | MATCH | — | MATCH |
| `down-gap` | `ONE·¦··TWO` | `M-l` | `ONE···two @9 +0` | `ONE···two @9 +0` | MATCH | — | MATCH |
| `cap-digit` | `¦42fOO-bar` | `M-c` | `42foo-bar @5 +0` | `42foo-bar @5 +0` | MATCH | — | MATCH |
| `cap-utf8` | `¦étÉ·x` | `M-c` | `Été·x @5 +0` | `Été·x @5 +0` | MATCH | — | MATCH |
| `up-shift` | `¦aBc·def` | `M-U` | `ABC·def @3 +0` | `aBc·def @0 +0` | DIVERGENCE | M | MATCH |
| `down-shift` | `¦AbC·def` | `M-L` | `abc·def @3 +0` | `AbC·def @0 +0` | DIVERGENCE | M | MATCH |
| `cap-shift` | `¦hELLo·world` | `M-C` | `Hello·world @5 +0` | `hELLo·world @0 +0` | DIVERGENCE | M | MATCH |
| `up-eol` | `hello¦` | `M-u` | `hello @5 +0` | `hello @5 +0` | MATCH | — | MATCH |
| `down-empty` | `¦` | `M-l` | `∅ @0 +0` | `∅ @0 +0` | MATCH | — | MATCH |
| `cap-punct` | `abc¦...` | `M-c` | `abc... @6 +0` | `abc... @6 +0` | MATCH | — | MATCH |
| `up-two` | `¦a·b·c` | `M-2 M-u` | `A·B·c @3 +0` | `A·B·c @3 +0` | MATCH | — | MATCH |
| `down-twice` | `¦A·B·C` | `M-l M-l` | `a·b·C @3 +0` | `a·b·C @3 +0` | MATCH | — | MATCH |
| `cap-zero` | `¦fOO` | `M-0 M-c` | `fOO @0 +0` | `fOO @0 +0` | MATCH | — | MATCH |
| `line-up` | `¦one-two··3a!` | `M-9 M-u` | `ONE-TWO··3A! @12 +0` | `ONE-TWO··3A! @12 +0` | MATCH | — | MATCH |
| `line-down` | `¦A_B,C··` | `M-1 2 M-l` | `a_b,c·· @7 +0` | `2a_B,C·· @2 +0` | DIVERGENCE | P | MATCH |
| `line-cap` | `¦fOO·bAR/bAZ` | `M-1 M-2 M-c` | `Foo·Bar/Baz @11 +0` | `Foo·Bar/Baz @11 +0` | MATCH | — | MATCH |
| `line-repeat` | `¦fOO·bAR/bAZ` | `M-c M-c M-c` | `Foo·Bar/Baz @11 +0` | `Foo·Bar/Baz @11 +0` | MATCH | — | MATCH |
| `back-up` | `one·two¦` | `M-- M-u` | `one·TWO @7 +0` | `one·two @7 +0` | DIVERGENCE | D | MATCH |
| `back-down` | `ONE·TWO¦` | `M-- M-l` | `ONE·two @7 +0` | `ONE·TWO @7 +0` | DIVERGENCE | D | MATCH |
| `back-cap` | `fOO·bAR¦` | `M-- M-c` | `fOO·Bar @7 +0` | `fOO·bAR @7 +0` | DIVERGENCE | D | MATCH |
| `back-mid` | `mi¦xed` | `M-- M-u` | `MIxed @2 +0` | `miXED @5 +0` | DIVERGENCE | D | MATCH |
| `back-gap` | `ABC·¦·DEF` | `M-- M-l` | `abc··DEF @4 +0` | `ABC··def @8 +0` | DIVERGENCE | D | MATCH |
| `back-bol` | `¦FOO·BAR` | `M-- M-l` | `FOO·BAR @0 +0` | `foo·BAR @3 +0` | DIVERGENCE | D | MATCH |
| `back-two` | `one·two·three¦` | `M-- 2 M-u` | `one·TWO·THREE @13 +0` | `one·two·three2 @14 +0` | DIVERGENCE | P | MATCH |
| `back-meta` | `aA·bB·cC¦` | `M-- M-2 M-c` | `Aa·Bb·Cc @8 +0` | `aA·bB·cC @8 +0` | DIVERGENCE | P | MATCH |
| `back-long` | `a·b·c·d·e·f·g·h·i·j·k·l·m¦` | `M-- M-2 M-u` | `a·B·C·D·E·F·G·H·I·J·K·L·M @25 +0` | `a·b·c·d·e·f·g·h·i·j·k·l·m @25 +0` | DIVERGENCE | P | MATCH |
| `back-utf8` | `äÉ¦` | `M-- M-l` | `äé @4 +0` | `äÉ @4 +0` | DIVERGENCE | D | MATCH |
| `back-line` | `A.B·C¦` | `M-- 9 M-l` | `a.b·c @5 +0` | `A.B·C9 @6 +0` | DIVERGENCE | P | MATCH |
| `back-zero` | `a¦·b` | `M-- 0 M-u` | `a·b @1 +0` | `a0·B @4 +0` | DIVERGENCE | P | MATCH |
| `char-empty` | `¦` | `C-t` | `∅ @0 +1` | `∅ @0 +0` | DIVERGENCE | C | MATCH |
| `char-one` | `q¦` | `C-t` | `q @1 +1` | `q @0 +0` | DIVERGENCE | C | MATCH |
| `char-bol` | `¦abc` | `C-t` | `abc @0 +1` | `bac @2 +0` | DIVERGENCE | C | MATCH |
| `char-mid` | `ab¦cd` | `C-t` | `acbd @3 +0` | `acbd @3 +0` | MATCH | — | MATCH |
| `char-eol` | `abc¦` | `C-t` | `acb @3 +0` | `acb @3 +0` | MATCH | — | MATCH |
| `char-utf8` | `é¦a` | `C-t` | `aé @3 +0` | `aé @3 +0` | MATCH | — | MATCH |
| `char-wide` | `é¦` | `C-t` | `é @2 +0` | `é @0 +0` | DIVERGENCE | C | MATCH |
| `char-zero` | `¦ab` | `M-0 C-t` | `ab @0 +0` | `ab @0 +0` | MATCH | — | MATCH |
| `char-two` | `a¦bcd` | `M-2 C-t` | `bcad @3 +0` | `bcad @3 +0` | MATCH | — | MATCH |
| `char-over` | `ab¦c` | `M-3 C-t` | `acb @3 +0` | `acb @3 +0` | MATCH | — | MATCH |
| `char-clamp` | `ab¦c` | `M-2 C-t` | `acb @3 +0` | `abc @3 +0` | DIVERGENCE | D | MATCH |
| `char-plain` | `a¦b` | `M-1 0 C-t` | `ba @2 +0` | `ab0 @3 +0` | DIVERGENCE | P | MATCH |
| `char-end2` | `abcd¦` | `M-2 C-t` | `abdc @4 +0` | `abcd @4 +0` | DIVERGENCE | D | MATCH |
| `char-twice` | `abcd¦` | `C-t C-t` | `abcd @4 +0` | `abcd @4 +0` | MATCH | — | MATCH |
| `char-back` | `ab¦cd` | `M-- C-t` | `abcd @2 +0` | `acbd @3 +0` | DIVERGENCE | D | MATCH |
| `char-back2` | `abc¦d` | `M-- 2 C-t` | `abcd @3 +0` | `abcd2 @5 +0` | DIVERGENCE | P | MATCH |
| `char-endneg` | `abc¦` | `M-- C-t` | `acb @3 +0` | `acb @3 +0` | MATCH | — | MATCH |
| `char-bol2` | `¦abc` | `M-2 C-t` | `abc @0 +1` | `bca @3 +0` | DIVERGENCE | C | MATCH |
| `word-empty` | `¦` | `M-t` | `∅ @0 +1` | `∅ @0 +0` | DIVERGENCE | W | MATCH |
| `word-one` | `solo¦` | `M-t` | `solo @4 +1` | `solo @4 +0` | DIVERGENCE | W | MATCH |
| `word-bol` | `¦abc·def` | `M-t` | `abc·def @0 +1` | `abc·def @0 +0` | DIVERGENCE | W | MATCH |
| `word-first` | `a¦bc·def` | `M-t` | `abc·def @1 +1` | `abc·def @1 +0` | DIVERGENCE | W | MATCH |
| `word-mid` | `one·tw¦o` | `M-t` | `two·one @7 +0` | `two·one @7 +0` | MATCH | — | MATCH |
| `word-gap` | `a·¦··bbb` | `M-t` | `bbb···a @7 +0` | `bbb···a @7 +0` | MATCH | — | MATCH |
| `word-punct` | `a¦._bc` | `M-t` | `bc._a @5 +0` | `bc._a @5 +0` | MATCH | — | MATCH |
| `word-eol` | `abc·def¦` | `M-t` | `def·abc @7 +0` | `def·abc @7 +0` | MATCH | — | MATCH |
| `word-space` | `abc·def··¦` | `M-t` | `def···abc @9 +0` | `def···abc @9 +0` | MATCH | — | MATCH |
| `word-shift` | `abc·def¦` | `M-T` | `def·abc @7 +0` | `abc·def @7 +0` | DIVERGENCE | M | MATCH |
| `word-plain` | `a¦·b·c` | `M-1 2 M-t` | `c·b·a @5 +0` | `b·a2·c @4 +0` | DIVERGENCE | P | MATCH |
| `word-bells` | `a¦` | `M-t M-t` | `a @1 +2` | `a @1 +0` | DIVERGENCE | W | MATCH |
| `word-zero` | `a¦·b` | `M-0 M-t` | `a·b @1 +0` | `a·b @1 +0` | MATCH | — | MATCH |
| `word-two` | `a¦·b·c·d` | `M-2 M-t` | `c·b·a·d @5 +0` | `b·c·a·d @5 +0` | DIVERGENCE | D | MATCH |
| `word-twice` | `a¦·b·c·d` | `M-t M-t` | `b·c·a·d @5 +0` | `b·c·a·d @5 +0` | MATCH | — | MATCH |
| `word-end2` | `a·b·c¦` | `M-2 M-t` | `c·b·a @5 +0` | `a·b·c @5 +0` | DIVERGENCE | D | MATCH |
| `word-over` | `a¦·b·c` | `M-9 M-t` | `c·b·a @5 +0` | `b·a·c @5 +0` | DIVERGENCE | D | MATCH |
| `word-back` | `a·b¦·c` | `M-- M-t` | `a·b·c @3 +1` | `a·c·b @5 +0` | DIVERGENCE | D | MATCH |
| `word-back2` | `a·b·c·d¦` | `M-- 2 M-t` | `a·b·c·d @7 +1` | `a·b·d2·c @8 +0` | DIVERGENCE | P | MATCH |
| `word-bol2` | `¦a·b·c` | `M-2 M-t` | `b·a·c @3 +0` | `a·b·c @0 +0` | DIVERGENCE | D | MATCH |
| `undo-up` | `¦aa·bb·cc` | `M-u C-_` | `aa·bb·cc @2 +0` | `aa·bb·cc @0 +0` | DIVERGENCE | U | MATCH |
| `undo-up2` | `¦aa·bb·cc` | `M-2 M-u C-_` | `aa·bb·cc @5 +0` | `AA·bb·cc @2 +0` | DIVERGENCE | D | MATCH |
| `undo-down` | `¦a` | `M-l C-_` | `a @1 +0` | `a @0 +0` | DIVERGENCE | U | MATCH |
| `undo-eol` | `abc¦` | `M-u C-_` | `∅ @0 +0` | `abc @3 +0` | DIVERGENCE | U | MATCH |
| `undo-back` | `one¦·two` | `M-- M-u C-_` | `one·two @3 +0` | `one·two @3 +0` | MATCH | — | MATCH |
| `undo-mid` | `a¦bc` | `C-t C-_` | `abc @1 +0` | `abc @1 +0` | MATCH | — | MATCH |
| `undo-char` | `abc¦` | `C-t C-_` | `abc @2 +0` | `abc @3 +0` | DIVERGENCE | U | MATCH |
| `undo-char2` | `ab¦cd` | `M-2 C-t C-_` | `abcd @2 +0` | `acbd @3 +0` | DIVERGENCE | D | MATCH |
| `undo-word` | `a¦·b·c` | `M-t C-_` | `a·b·c @3 +0` | `a·b·c @1 +0` | DIVERGENCE | U | MATCH |
| `undo-word2` | `a·¦b·c` | `M-2 M-t C-_` | `a·b·c @5 +0` | `b·a·c @3 +0` | DIVERGENCE | D | MATCH |

## Reduced reproductions

[The minimizer](transpose/minimize.py) deletes contiguous runs of setup characters, tries cheaper positions and removes contiguous argument or repeat tokens. It keeps the command under test and any trailing undo. It reruns both binaries until none of those reductions preserves the differing fields, both bell counts, which buffers changed, and whether ruline inserted extra text. For the nested Meta-digit rows it also requires GNU to produce a different buffer from the plain-digit form. This is local minimality under those operations. A different alphabet or failure signature can produce other witnesses.

All [47 reductions](transpose/minimized.json) diverged on main. They contain 43 distinct key streams because several edge failures collapse to the same witness. The hex column includes the observation and Enter suffix. For example, `14 1d 0d` sends C-t on an empty line. The GNU capture contains `07` immediately after the prompt, main lacks it, and the patched capture contains one bell.

| Original ID | Reduced setup | Keys | Sent hex | GNU 8.3 | Main | Patched |
|---|---|---|---|---|---|---|
| `up-shift` | `¦f` | `M-U` | `66021b551d0d` | `F @1 +0` | `f @0 +0` | MATCH |
| `down-shift` | `¦A` | `M-L` | `41021b4c1d0d` | `a @1 +0` | `A @0 +0` | MATCH |
| `cap-shift` | `¦d` | `M-C` | `64021b431d0d` | `D @1 +0` | `d @0 +0` | MATCH |
| `line-down` | `¦A` | `M-1 2 M-l` | `41021b31321b6c1d0d` | `a @1 +0` | `2a @2 +0` | MATCH |
| `back-up` | `o¦` | `M-- M-u` | `6f1b2d1b751d0d` | `O @1 +0` | `o @1 +0` | MATCH |
| `back-down` | `O¦` | `M-- M-l` | `4f1b2d1b6c1d0d` | `o @1 +0` | `O @1 +0` | MATCH |
| `back-cap` | `f¦` | `M-- M-c` | `661b2d1b631d0d` | `F @1 +0` | `f @1 +0` | MATCH |
| `back-mid` | `m¦d` | `M-- M-u` | `6d64021b2d1b751d0d` | `Md @1 +0` | `mD @2 +0` | MATCH |
| `back-gap` | `A¦F` | `M-- M-l` | `4146021b2d1b6c1d0d` | `aF @1 +0` | `Af @2 +0` | MATCH |
| `back-bol` | `¦R` | `M-- M-l` | `52021b2d1b6c1d0d` | `R @0 +0` | `r @1 +0` | MATCH |
| `back-two` | `e¦` | `M-- 2 M-u` | `651b2d321b751d0d` | `E @1 +0` | `e2 @2 +0` | MATCH |
| `back-meta` | `a·B·C¦` | `M-- M-2 M-c` | `61204220431b2d1b321b631d0d` | `A·B·C @5 +0` | `a·B·C @5 +0` | MATCH |
| `back-long` | `k·l·m¦` | `M-- M-2 M-u` | `6b206c206d1b2d1b321b751d0d` | `K·L·M @5 +0` | `k·l·m @5 +0` | MATCH |
| `back-utf8` | `É¦` | `M-- M-l` | `c3891b2d1b6c1d0d` | `é @2 +0` | `É @2 +0` | MATCH |
| `back-line` | `C¦` | `M-- 9 M-l` | `431b2d391b6c1d0d` | `c @1 +0` | `C9 @2 +0` | MATCH |
| `back-zero` | `¦` | `M-- 0 M-u` | `1b2d301b751d0d` | `∅ @0 +0` | `0 @1 +0` | MATCH |
| `char-empty` | `¦` | `C-t` | `141d0d` | `∅ @0 +1` | `∅ @0 +0` | MATCH |
| `char-one` | `q¦` | `C-t` | `71141d0d` | `q @1 +1` | `q @0 +0` | MATCH |
| `char-bol` | `¦bc` | `C-t` | `626301141d0d` | `bc @0 +1` | `cb @2 +0` | MATCH |
| `char-wide` | `é¦` | `C-t` | `c3a9141d0d` | `é @2 +0` | `é @0 +0` | MATCH |
| `char-clamp` | `ab¦` | `M-2 C-t` | `61621b32141d0d` | `ba @2 +0` | `ab @2 +0` | MATCH |
| `char-plain` | `ab¦` | `M-1 0 C-t` | `61621b3130141d0d` | `ba @2 +0` | `a0b @3 +0` | MATCH |
| `char-end2` | `cd¦` | `M-2 C-t` | `63641b32141d0d` | `dc @2 +0` | `cd @2 +0` | MATCH |
| `char-back` | `a¦d` | `M-- C-t` | `6164021b2d141d0d` | `ad @1 +0` | `da @2 +0` | MATCH |
| `char-back2` | `c¦d` | `M-- 2 C-t` | `6364021b2d32141d0d` | `cd @1 +0` | `cd2 @3 +0` | MATCH |
| `char-bol2` | `¦bc` | `C-t` | `626301141d0d` | `bc @0 +1` | `cb @2 +0` | MATCH |
| `word-empty` | `¦` | `M-t` | `1b741d0d` | `∅ @0 +1` | `∅ @0 +0` | MATCH |
| `word-one` | `¦` | `M-t` | `1b741d0d` | `∅ @0 +1` | `∅ @0 +0` | MATCH |
| `word-bol` | `¦` | `M-t` | `1b741d0d` | `∅ @0 +1` | `∅ @0 +0` | MATCH |
| `word-first` | `¦` | `M-t` | `1b741d0d` | `∅ @0 +1` | `∅ @0 +0` | MATCH |
| `word-shift` | `c·f¦` | `M-T` | `6320661b541d0d` | `f·c @3 +0` | `c·f @3 +0` | MATCH |
| `word-plain` | `b·c¦` | `M-1 2 M-t` | `6220631b31321b741d0d` | `c·b @3 +0` | `c2·b @4 +0` | MATCH |
| `word-bells` | `¦` | `M-t M-t` | `1b741b741d0d` | `∅ @0 +2` | `∅ @0 +0` | MATCH |
| `word-two` | `a·b·¦` | `M-2 M-t` | `612062201b321b741d0d` | `b··a @4 +0` | `a··b @4 +0` | MATCH |
| `word-end2` | `b·c¦` | `M-2 M-t` | `6220631b321b741d0d` | `c·b @3 +0` | `b·c @3 +0` | MATCH |
| `word-over` | `·b·c¦` | `M-9 M-t` | `206220631b391b741d0d` | `c··b @4 +0` | `·c·b @4 +0` | MATCH |
| `word-back` | `a·¦c` | `M-- M-t` | `612063021b2d1b741d0d` | `a·c @2 +1` | `c·a @3 +0` | MATCH |
| `word-back2` | `¦` | `M-- 2 M-t` | `1b2d321b741d0d` | `∅ @0 +1` | `2 @1 +0` | MATCH |
| `word-bol2` | `¦b·c` | `M-2 M-t` | `622063011b321b741d0d` | `c·b @3 +0` | `b·c @0 +0` | MATCH |
| `undo-up` | `¦c` | `M-u C-_` | `63021b751f1d0d` | `c @1 +0` | `c @0 +0` | MATCH |
| `undo-up2` | `¦a·` | `M-2 M-u C-_` | `6120011b321b751f1d0d` | `a· @2 +0` | `A· @1 +0` | MATCH |
| `undo-down` | `¦a` | `M-l C-_` | `61021b6c1f1d0d` | `a @1 +0` | `a @0 +0` | MATCH |
| `undo-eol` | `c¦` | `M-u C-_` | `631b751f1d0d` | `∅ @0 +0` | `c @1 +0` | MATCH |
| `undo-char` | `bc¦` | `C-t C-_` | `6263141f1d0d` | `bc @1 +0` | `bc @2 +0` | MATCH |
| `undo-char2` | `ab¦` | `M-2 C-t C-_` | `61621b32141f1d0d` | `ab @1 +0` | `ba @2 +0` | MATCH |
| `undo-word` | `a·¦c` | `M-t C-_` | `612063021b741f1d0d` | `a·c @3 +0` | `a·c @2 +0` | MATCH |
| `undo-word2` | `a·¦b·` | `M-2 M-t C-_` | `6120622002021b321b741f1d0d` | `a·b· @4 +0` | `b·a· @3 +0` | MATCH |
