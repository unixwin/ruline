# History handling in ruline against GNU Readline 8.3

**90 paired cases. 44 divergences on main, 19 after the prototype.** All 22 minimized file-load failures now match GNU. Three other failures in live recall also passed after the change. Every original match stayed a match.

I tested `unixwin/ruline` at [main `6ac3769`](https://github.com/unixwin/ruline/commit/6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c) and the same tree with [the reader change](https://github.com/unixwin/ruline/commit/2f780cc49d064c240b301821219fcc9186e3094d) and [whole-entry navigation](https://github.com/unixwin/ruline/commit/9a3f4c0026859ccb796a38c5e68a192bffc14bc9) on `codex/c80-ruline-history`. The cases were reconstructed independently. Each input counts once, even when several fields differ. The earlier campaign's input list was unavailable, so the totals cannot establish one-to-one coverage.

| Case family | Pairs | Main MATCH | Main DIVERGENCE | Patched MATCH | Patched DIVERGENCE |
|---|---:|---:|---:|---:|---:|
| E · Expansion | 13 | 10 | 3 | 10 | 3 |
| S · Search and navigation | 19 | 12 | 7 | 15 | 4 |
| L · File loading | 34 | 12 | 22 | 34 | 0 |
| W · Write, append, truncate | 10 | 6 | 4 | 6 | 4 |
| H · Stifling | 6 | 3 | 3 | 3 | 3 |
| T · Timestamp conversion | 8 | 3 | 5 | 3 | 5 |
| **Full corpus** | **90** | **46** | **44** | **71** | **19** |
| **Minimized reproductions only** | **44** | **0** | **44** | **25** | **19** |

## What the measurements mean

[The C driver](c80-ruline-history/driver.c) was compiled once against the checkout's clean-room declarations and linked into two test executables with static archives. The ruline binary calls the actual blocking `readline()` exported by `readline-abi`. The other calls GNU Readline 8.3, built from the upstream source tarball. The system library was 8.2. No shell served as a comparator.

[The runner](c80-ruline-history/run.py) starts a fresh process on a 24 × 80 PTY for each side of each case. Each has an isolated working directory and HOME, `INPUTRC=/dev/null`, `LC_ALL=C` and `TERM=xterm`. It waits for the prompt, sends the scripted input one character at a time, answers cursor-position requests with row 1, column 1 and drains output through terminal close. The fixed response emulates the prompt anchor only. Cursor measurements come from the editor.

* Seeds go through `add_history` in order. Loads use the exact file bytes before editing, then Ctrl-P recalls the last available entry. The driver records the loaded list, base, read count, flags and status before that recall.
* Ctrl-R, Ctrl-P and Ctrl-N use the editors' own bindings. Ctrl-T and Ctrl-Y invoke `rl_history_search_backward` and `rl_history_search_forward` through explicit bindings. The `find`, `prefix` and `pos` operations search for the typed buffer using the corresponding History API.
* Every script ends with **Ctrl-]**. Its binding runs the selected application operation, snapshots `rl_line_buffer` and zero-based byte offset `rl_point`, then sets `rl_done`. The runner checks the returned line against that snapshot. For expansion the binding calls `history_expand`, records output and status, and installs successful results with point at the end. Expansion errors retain the typed input. For file writes and timestamps it adds nonempty typed text first. For stifling it applies the limit before adding typed text. Truncation runs directly on the fixture.
* **MATCH** requires equal live and accepted text, point, BEL count and all recorded operation results, including saved bytes and selected metadata. Any difference gives **DIVERGENCE**. Timestamp observations use explicit stamps to avoid comparing clocks. The `tty` field preserves all emitted bytes as hex. The verdict excludes version and raw display encoding. The editors repaint differently even on successful controls, and none of the full pairs had identical raw output. A second run of both corpora on both revisions reproduced every semantic observation. Some repaint bytes varied.

| Evidence | Inputs | GNU vs main | GNU vs patched |
|---|---|---|---|
| Original cases | [cases.jsonl](c80-ruline-history/cases.jsonl) | [main.jsonl](c80-ruline-history/main.jsonl) | [patched.jsonl](c80-ruline-history/patched.jsonl) |
| Reduced cases | [minimized.jsonl](c80-ruline-history/minimized.jsonl) | [main-min.jsonl](c80-ruline-history/main-min.jsonl) | [patched-min.jsonl](c80-ruline-history/patched-min.jsonl) |

Each pair has a stable ID, verdict, differing fields and both observations. [The minimizer](c80-ruline-history/minimize.py) first reproduces the failure on main. It then deletes keys, seed entries, characters within nonempty seeds, file bytes and stamp characters to a fixed point. It also tries deleting an older seed and its corresponding Ctrl-P together. The operation, options other than stamp text, final Ctrl-] and file features (terminal LF, CRLF, blank record, timestamp-like marker) stay fixed. It retains the differing fields, bell counts, relevant empty/nonempty buffer distinction and direction of list-length, read-count and time discrepancies. Point may converge if different buffers shrink. These are deletion-minimal witnesses under those constraints. A metadata failure can reduce to Ctrl-] alone. Minima are replayed separately and excluded from the full-corpus counts.

## Largest class and prototype

Of the 22 failing load cases, 8 exercised ranges, 5 multiline assembly, 4 marker selection, 3 blank or stifled records and 2 incomplete last lines. The common fault in [`readline-abi/src/history.rs`](../readline-abi/src/history.rs), `read_history_impl`, was treating nonempty fragments as entries. The old reader counted timestamp records toward bounds, discarded blank records before counting, treated the upper bound as inclusive, and published the number of successful insertions. It also persisted an inferred comment marker globally and never assembled multiline history.

The reader now scans LF-terminated records, strips a CR before LF, and recognizes a configured marker followed by a digit. With no configured marker it can infer `#` from the beginning of the file for this read. A separate count advances over non-timestamp records, including blank, skipped, joined and stifled records. After skipping to `from`, it tests `to` **after** processing the next record. That detail explains why the plain file in `L-zeroend` yields one entry while a timestamp at the start of `L-tszero` yields none. The multiline accumulator flushes at markers and EOF. `finish_multiline` preserves the existing entry's timestamp and caller data when a read continues its text.

A reader-only run still put point at byte 1 on `a\nb` in four load cases. GNU put point at byte 3. [`readline-abi/src/live.rs`](../readline-abi/src/live.rs) now opts the blocking C editor into whole-entry navigation in `abi_editor`. In [`src/engine.rs`](../src/engine.rs), `land_on_earlier_entry` moves to the entry end in this mode. `up_command` and `down_command` traverse entries even within multiline text. `get_history_navigation_based_on_line_buffer` saves the draft without implicitly prefix-filtering it, and `previous_history` and `next_history` allow consecutive duplicates through [`HistoryCursor::get_search_filter`](../src/history/cursor.rs). `walk_and_report` distinguishes entries by ID when their text is equal. The default Rust editor retains its original navigation policy.

### Minimized DIVERGENCE on main → MATCH on the branch

In the following tables, text in backticks uses escaped newlines. A range is the argument pair passed to `read_history_range`. “Read” means `history_lines_read_from_file`. Where only two values are shown, GNU comes first and main second. All rows implicitly end with Ctrl-].

| ID | Minimal input | GNU / main observation |
|---|---|---|
| L-partial | `a\nb`, Ctrl-P | Recalled `a` / `b` |
| L-bare | `x`, Ctrl-P | Empty / `x` |
| L-blank, L-crblank | `\n` or `\r\n` | Read 1 / 0, both lists empty |
| L-zero | `b\n`, limit 0 | Read 1 / 0, both lists empty |
| L-head | `b\nc\n`, (0,1), Ctrl-P | Recalled `b` / `c`, read 1 / 2 |
| L-middle | `a\nb\nc\n`, (1,2), Ctrl-P | Recalled `b` / `c`, both read 2 |
| L-skip, L-beyond, L-equal | `b\n` (1,−1), `b\n` (3,−1), `c\n` (1,1) | Read 1 / 0, both lists empty |
| L-inverted | `a\nb\nc\nd\n`, (2,1), Ctrl-P | Recalled `c` / `d`, read 3 / 2 |
| L-hole | `\na\nb\n`, (1,2), Ctrl-P | Recalled `a` / `b`, read 2 / 1 |
| L-tsrange | `#1\na\n#2\nb\n`, marker `#`, (1,2), Ctrl-P | Recalled `b` / `a`, read 2 / 1 |
| L-auto | `#1\n`, no marker | Comment byte 0 / 35 |
| L-late | `a\n#1\n`, no marker, Ctrl-P | Recalled `#1` / `a` |
| L-custom | `@1\n`, marker `@` | Empty list / literal `@1` |
| L-literal | `#1\n`, marker `@`, Ctrl-P | Recalled `#1` / empty |
| L-multi | `#1\na\nb\n`, marker `#`, multiline, Ctrl-P | Recalled `a\nb` / `b` |
| L-continue | `a\nb\n`, multiline, Ctrl-P | Recalled `a\nb` / `b` |
| L-boundary | `a\n\nb\n#2\n`, marker `#`, multiline | One `a\n\nb` / two entries `a`, `b` |
| L-prior | Seed `a`, file `b\n`, multiline, Ctrl-P | Recalled `a\nb` / `b` |
| L-auto-multi | `#1\na\nb\n`, marker `#`, write timestamps, Ctrl-P | Multiline flag 1 / 0, recalled `a\nb` / `b` |
| S-typed | Seed `c`, type `z`, Ctrl-P | Recalled `c` / kept `z` |
| S-lines | Seed `\n`, Ctrl-P | Same buffer, point 1 / 0 |
| S-dupe | Seed `a`, `b`, `b`, Ctrl-P twice | Recalled `b` / `a` |

### Minimized DIVERGENCE on both revisions

| ID | Minimal input | GNU / ruline | Source localization and follow-up |
|---|---|---|---|
| E-reverse, E-caret, E-short | Seed `a`, type `!:2-1`, `!:2^` or `!^-0` | Error −1, bad word specifier / success 1, `a` | `history.rs::get_history_word_specifier` returns `None` for a consumed descending range. `history_expand_internal` then selects the entire event. Return the parser's error variant for that path. |
| S-next, S-oldest | Empty history, Ctrl-N, or seed `c`, Ctrl-P twice | 1 BEL / 0 | `src/engine.rs::walk_and_report` signals an inapplicable move. The default navigation path in `live.rs::AbiEditMode::route` runs natively and never reaches `live.rs::ring_bell`. Distinguish end-of-history from empty-list Ctrl-P before ringing. |
| S-failed, S-exhaust | Empty history, Ctrl-R `z`, or seed `b`, Ctrl-R `b` Ctrl-R | 1 BEL / 0 | `src/engine.rs::retarget_isearch_needle` and `handle_history_search_event` keep the prior match or empty cursor without audible failure. Report failed initial and repeated searches through the bell hook. |
| W-missing | Absent file, append typed `d` | ENOENT (2), no file / success, `d\n` | `history.rs::append_history` opens with `create(true)`. Open an existing file for append. |
| W-crlf, W-blank, W-partial | Truncate to one line, file `b\r\n`, `\n` or `b` | Original bytes / `b\n`, empty or `b\n` | `history.rs::history_truncate_file` filters empty fragments and rewrites endings. Select a byte suffix at a record boundary and preserve its bytes. |
| H-trim, H-off, H-negative | Seeds `b`, `c` with limit 1, or seed `a` with limit 0 or −1 | Offset 2 / 1 or 1 / 0 | `history.rs::stifle_history` clamps the offset. GNU retains the pre-trim offset. Audit users of that offset before allowing it to exceed length. |
| T-unconfigured, T-custom, T-ignored | Type `x`, set stamp `#2` without marker, `@2` with `@`, or `#2` with `@` | Seconds 0 / 2, 2 / 0, 0 / 2 | `history.rs::history_get_time` calls the fixed `#` predicate. Check the active marker for explicit timestamp conversion. |
| T-suffix, T-signed | Type `x`, marker `#`, stamp `#2x` or `#-2` | Seconds 2 / 0 or −2 / 0 | `history_get_time` requires an initial digit and parses the complete remainder. GNU accepts a signed decimal prefix here. |

All `history.rs` and `live.rs` references above are under `readline-abi/src/`. Timestamp recognition during a file read and numeric conversion by `history_get_time` are separate operations. A custom marker can now split records correctly while the time accessor still returns zero. The prototype covers the tested file shapes. It does not establish parity for arbitrary malformed files, binary data, or every combination of ranges and mixed timestamp styles.

### MATCH on both revisions

The complete scripts and results are in the linked JSONL files. Grouping these by ID keeps the controls visible next to the failures.

| Family | Case IDs, with the prefix in the first column | What agreed |
|---|---|---|
| E- | last, relative, word, substring, range, substitute, quick, print, missing, quote | Event selection, substitutions, printing, error output and quote inhibition. `E-print` returned 2 and `E-missing` returned −1. |
| S- | prev, draft, prefix, again, forward, miss, reverse, abort, cursor, substr, anchor, pos | Recall, draft restoration, prefix and incremental search, and direct search APIs. `S-cursor` finished at byte 2 of `abc`. `S-miss` emitted one BEL on each side. |
| L- | plain, empty, missing, crlf, cap, zeroend, tshead, tszero, nondigit, timestamp, newest, no-marker | Ordinary records, missing file, retained tail, bounds, marker controls and explicit timestamp association. |
| W- | write, write-time, append, raw, tail, none | File contents and return values, including `#42\ncmd\n` for a timestamped write and `ax\n` for append after a partial line. |
| H- | roll, restore, drop | Full-capacity eviction, unstifling and suppressing new entries under a zero cap. |
| T- | valid, zero, invalid | Numeric, zero and nonnumeric stamps with marker `#`. |

## Existing suite and regression checks

Counts include both workspace crates, integrations and doctests. [suite.txt](c80-ruline-history/suite.txt) preserves target totals and the failure names. I compared the names as sets. In every configuration the sets were identical. The inherited failures were in engine and painter tests. Changing both terminal settings removed them on the unmodified tree as well. The two added tests cover [file reads](../readline-abi/tests/history_file.rs) and `whole_entry_navigation_keeps_duplicate_steps_and_the_draft` in `src/engine.rs`.

| Configuration | Main passed | Main failed | Patched passed | Patched failed | Ignored per run |
|---|---:|---:|---:|---:|---:|
| All features, inherited `TERM=dumb`, `NO_COLOR=1` | 2816 | 10 | 2818 | 10 | 7 |
| All features, `TERM=xterm`, `NO_COLOR` unset | 2826 | 0 | 2828 | 0 | 7 |
| Default features, `TERM=xterm`, `NO_COLOR` unset | 2795 | 0 | 2797 | 0 | 7 |

```sh
cargo test --locked --workspace --all-features --no-fail-fast -- --test-threads=1
env -u NO_COLOR TERM=xterm cargo test --locked --workspace --all-features --no-fail-fast -- --test-threads=1
env -u NO_COLOR TERM=xterm cargo test --locked --workspace --no-fail-fast -- --test-threads=1
sh readline-abi/scripts/smoke.sh
```

The C smoke and symbol audit passed on both revisions. With a local `readline.pc` pointing to the same GNU build, `sh readline-abi/tests/conformance/run.sh` passed all 567 oracle lines on each revision. On the patch, `cargo fmt --all -- --check` and `cargo clippy --workspace --locked --all-features --all-targets -- -D warnings` passed.

## Replay

I used Debian x86-64, GCC 14.2.0, Python 3.12.14 and Rust 1.101.0. The harness needs Python 3.11 or newer for terminal sizing. From this branch's root, `python3 -B cloud-reports/c80-ruline-history/verify.py` checks the saved runs, recomputes verdicts and BEL counts, and requires the original matches and every load case to pass. To run fresh pairs without changing branches, use the commands below. The temporary directory keeps the archives and output available for inspection.

```sh
set -eu
h="$PWD/cloud-reports/c80-ruline-history"
d=$(mktemp -d)
(
  cd "$d"
  curl -fsSLO https://deb.debian.org/debian/pool/main/r/readline/readline_8.3.orig.tar.gz
  echo 'fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc  readline_8.3.orig.tar.gz' | sha256sum -c -
  tar -xzf readline_8.3.orig.tar.gz
  cd readline-8.3
  ./configure --disable-shared
  make -j4 static
)
mkdir "$d/base"
git archive 6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c | tar -x -C "$d/base"
for rev in main patched; do
  src="$PWD"
  if [ "$rev" = main ]; then src="$d/base"; fi
  cargo build --manifest-path "$src/Cargo.toml" --locked -p readline-abi --target-dir "$d/$rev"
  "$h/build.sh" "$d/$rev" "$d/readline-8.3/libreadline.a" "$d/$rev/debug/libreadline.a"
  "$h/run.py" "$d/$rev/gnu" "$d/$rev/ruline" "$d/$rev.jsonl"
  "$h/run.py" "$d/$rev/gnu" "$d/$rev/ruline" "$d/$rev-min.jsonl" --cases "$h/minimized.jsonl"
done
python3 -B "$h/verify.py" "$d"
python3 -B "$h/minimize.py" "$d/main/gnu" "$d/main/ruline" "$d/reduced.jsonl"
diff -u "$h/minimized.jsonl" "$d/reduced.jsonl"
```
