//! In-process plugin harness for the live bridge (ruline#8, niubash#775).
//!
//! The `extern "C"` functions below are plugins: they bind keys, read and
//! edit `rl_line_buffer`/`rl_point`/`rl_mark`, set `rl_done`, push input back
//! and complete through `rl_attempted_completion_function`, using only the
//! exported GNU ABI, exactly as a C plugin loaded into the process would.
//! Keys go through `live::AbiEditMode` (the routing a ruline editor runs at
//! parse time) and the resulting host commands through
//! `live::AbiCommandHandler` (what the engine runs synchronously inside
//! `read_line`), so each test follows a key from the keyboard to the edited
//! line without a terminal.
//!
//! The ABI keymaps and line are process globals: every test holds `LOCK` and
//! restores the bindings it changed.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::ptr;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use readline::live::{self, AbiCommandHandler, AbiEditMode, CompletionRouting};
use readline::*;
use ruline::{
    EditMode, Emacs, HostCommandHandler, HostCommandStatus, HostInvocation, HostLine,
    KeyCombination, PromptEditMode, PromptViMode, Reedline, ReedlineEvent, ReedlineRawEvent,
    SearchDirection, SearchQuery, Vi,
};

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Command = unsafe extern "C" fn(c_int, c_int) -> c_int;

// --- Keys ------------------------------------------------------------------

fn key(code: KeyCode, modifiers: KeyModifiers) -> ReedlineRawEvent {
    ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).expect("a key press")
}

fn ch(c: char) -> ReedlineRawEvent {
    key(KeyCode::Char(c), KeyModifiers::NONE)
}

fn ctrl(c: char) -> ReedlineRawEvent {
    key(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn alt(c: char) -> ReedlineRawEvent {
    key(KeyCode::Char(c), KeyModifiers::ALT)
}

fn combo(modifier: KeyModifiers, key_code: KeyCode) -> KeyCombination {
    KeyCombination { modifier, key_code }
}

fn emacs() -> AbiEditMode {
    AbiEditMode::new(Box::<Emacs>::default())
}

/// What plain ruline emacs makes of `keys` — the native reading a key with
/// an unchanged binding must get.
fn native(keys: Vec<ReedlineRawEvent>) -> ReedlineEvent {
    let mut emacs = Emacs::default();
    let mut events: Vec<ReedlineEvent> = keys.into_iter().map(|k| emacs.parse_event(k)).collect();
    if events.len() == 1 {
        events.remove(0)
    } else {
        ReedlineEvent::Multiple(events)
    }
}

fn payload(event: ReedlineEvent) -> String {
    match event {
        ReedlineEvent::ExecuteHostCommand(payload) => {
            assert!(live::is_dispatch_command(&payload), "{payload}");
            payload
        }
        other => panic!("expected a dispatched key, got {other:?}"),
    }
}

/// Run a dispatched key against a line, as the engine does inside
/// `read_line` (count 1, no explicit argument).
fn run(payload: &str, buffer: &str, point: usize) -> (HostCommandStatus, HostLine) {
    run_with_count(payload, buffer, point, 1, false)
}

fn run_with_count(
    payload: &str,
    buffer: &str,
    point: usize,
    count: i32,
    explicit_count: bool,
) -> (HostCommandStatus, HostLine) {
    let mut handler = AbiCommandHandler::new();
    let mut line = HostLine {
        buffer: buffer.into(),
        insertion_point: point,
        ..HostLine::default()
    };
    let invocation = HostInvocation {
        command: payload,
        count,
        explicit_count,
    };
    let status = handler.run(&invocation, &mut line);
    (status, line)
}

// --- Binding guard -----------------------------------------------------------

fn standard_map() -> Keymap {
    ptr::addr_of_mut!(emacs_standard_keymap).cast()
}

fn vi_insert_map() -> Keymap {
    ptr::addr_of_mut!(vi_insertion_keymap).cast()
}

/// Rebinds a key sequence in a keymap and puts the original function back
/// when dropped, so tests do not leak bindings into each other.  Only used
/// on sequences GNU binds to a function (or to nothing).
struct Rebind {
    spelling: CString,
    map: Keymap,
    previous: Option<Command>,
}

impl Rebind {
    fn function(spelling: &str, function: Option<Command>, map: Keymap) -> Self {
        let guard = Self::save(spelling, map);
        let rc = unsafe { rl_bind_keyseq_in_map(guard.spelling.as_ptr(), function, map) };
        assert_eq!(rc, 0, "binding {spelling}");
        guard
    }

    fn macro_text(spelling: &str, text: &CStr, map: Keymap) -> Self {
        let guard = Self::save(spelling, map);
        let rc = unsafe { rl_macro_bind(guard.spelling.as_ptr(), text.as_ptr(), map) };
        assert_eq!(rc, 0, "binding {spelling}");
        guard
    }

    fn save(spelling: &str, map: Keymap) -> Self {
        let spelling = CString::new(spelling).unwrap();
        let mut raw = [0 as c_char; 64];
        let mut length: c_int = 0;
        let rc = unsafe { rl_translate_keyseq(spelling.as_ptr(), raw.as_mut_ptr(), &mut length) };
        assert_eq!(rc, 0);
        let mut kind: c_int = -1;
        let previous = unsafe { rl_function_of_keyseq(raw.as_ptr(), map, &mut kind) };
        assert_eq!(kind, ISFUNC as c_int, "{spelling:?} is a function slot");
        Rebind {
            spelling,
            map,
            previous,
        }
    }
}

impl Drop for Rebind {
    fn drop(&mut self) {
        unsafe { rl_bind_keyseq_in_map(self.spelling.as_ptr(), self.previous, self.map) };
    }
}

// --- Plugins -------------------------------------------------------------------

static CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_COUNT: AtomicI32 = AtomicI32::new(0);
static LAST_KEY: AtomicI32 = AtomicI32::new(0);
static LAST_NUMERIC_ARG: AtomicI32 = AtomicI32::new(0);
static LAST_EXPLICIT_ARG: AtomicI32 = AtomicI32::new(0);
static LAST_EDITING_MODE: AtomicI32 = AtomicI32::new(-1);
static SEEN_KEYSEQ: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn note_call(count: c_int, key: c_int) {
    CALLS.fetch_add(1, Ordering::SeqCst);
    LAST_COUNT.store(count, Ordering::SeqCst);
    LAST_KEY.store(key, Ordering::SeqCst);
    unsafe {
        LAST_NUMERIC_ARG.store(rl_numeric_arg, Ordering::SeqCst);
        LAST_EXPLICIT_ARG.store(rl_explicit_arg, Ordering::SeqCst);
        LAST_EDITING_MODE.store(rl_editing_mode, Ordering::SeqCst);
        let keyseq = std::slice::from_raw_parts(
            rl_executing_keyseq as *const u8,
            rl_key_sequence_length as usize,
        );
        *SEEN_KEYSEQ.lock().unwrap() = keyseq.to_vec();
    }
}

/// The line as a plugin sees it: `rl_line_buffer[..rl_end]`.
unsafe fn line_bytes() -> Vec<u8> {
    std::slice::from_raw_parts(rl_line_buffer as *const u8, rl_end as usize).to_vec()
}

/// Wrap the word before point in brackets with `rl_insert_text`, moving
/// `rl_point` around — the classic "edit the word at point" plugin.
unsafe extern "C" fn bracket_word(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    let line = line_bytes();
    let point = rl_point as usize;
    let start = line[..point]
        .iter()
        .rposition(|byte| *byte == b' ')
        .map_or(0, |space| space + 1);
    rl_point = start as c_int;
    rl_insert_text(c"[".as_ptr());
    rl_point = point as c_int + 1;
    rl_insert_text(c"]".as_ptr());
    0
}

/// Upper-case the whole line through `rl_replace_line`.
unsafe extern "C" fn shout_line(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    let upper = CString::new(line_bytes().to_ascii_uppercase()).unwrap();
    rl_replace_line(upper.as_ptr(), 0);
    0
}

/// Accept the line (`rl_done`), recording the argument it was run with.
unsafe extern "C" fn accept_line_now(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_done = 1;
    0
}

/// End input the way a plugin handling `^D` on its own would.
unsafe extern "C" fn end_of_input(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_done = 1;
    rl_eof_found = 1;
    0
}

/// Queue the next keys: `rl_execute_next` then `rl_stuff_char`.
unsafe extern "C" fn push_back_keys(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_execute_next(c_int::from(b'x'));
    rl_stuff_char(c_int::from(b'y'));
    0
}

/// Drop the mark after the first character, move point to the end, and
/// report below the prompt the GNU way (`rl_on_new_line`, then a redisplay).
unsafe extern "C" fn mark_and_report(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_mark = 1;
    rl_point = rl_end;
    rl_on_new_line();
    rl_redisplay();
    0
}

/// Insert a multibyte arrow at point.
unsafe extern "C" fn insert_arrow(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_insert_text(c"→".as_ptr());
    0
}

/// Insert a byte that is not UTF-8.
unsafe extern "C" fn insert_raw_byte(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    rl_insert_text(c"\xff".as_ptr());
    0
}

unsafe extern "C" fn record_keymap(count: c_int, key: c_int) -> c_int {
    note_call(count, key);
    KEYMAP_SEEN.store(rl_get_keymap() as usize, Ordering::SeqCst);
    0
}

static KEYMAP_SEEN: AtomicUsize = AtomicUsize::new(0);

// --- Completion plugin -----------------------------------------------------------

static WORDS: [&CStr; 3] = [c"checkout", c"cherry-pick", c"commit"];
static NEXT_WORD: AtomicUsize = AtomicUsize::new(0);
static COMPLETION_START: AtomicI32 = AtomicI32::new(-1);
static DISPLAYED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A `malloc`ed copy, which the ABI frees with `free` (`strdup` is
/// `_strdup` on MSVC).
unsafe fn malloc_copy(text: &CStr) -> *mut c_char {
    let bytes = text.to_bytes_with_nul();
    let copy = libc::malloc(bytes.len()) as *mut c_char;
    if !copy.is_null() {
        ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), copy, bytes.len());
    }
    copy
}

unsafe extern "C" fn git_generator(text: *const c_char, state: c_int) -> *mut c_char {
    if state == 0 {
        NEXT_WORD.store(0, Ordering::SeqCst);
    }
    let prefix = CStr::from_ptr(text).to_bytes();
    loop {
        let index = NEXT_WORD.fetch_add(1, Ordering::SeqCst);
        let Some(word) = WORDS.get(index) else {
            return ptr::null_mut();
        };
        if word.to_bytes().starts_with(prefix) {
            return malloc_copy(word);
        }
    }
}

unsafe extern "C" fn git_completion(
    text: *const c_char,
    start: c_int,
    _end: c_int,
) -> *mut *mut c_char {
    COMPLETION_START.store(start, Ordering::SeqCst);
    rl_attempted_completion_over = 1;
    rl_completion_matches(text, Some(git_generator))
}

/// A display hook in the GNU idiom: list the matches, then redraw with
/// `rl_forced_update_display`.
unsafe extern "C" fn record_matches(matches: *mut *mut c_char, len: c_int, _max: c_int) {
    let mut displayed = DISPLAYED.lock().unwrap();
    displayed.clear();
    for index in 0..=len as usize {
        let item = *matches.add(index);
        displayed.push(CStr::from_ptr(item).to_string_lossy().into_owned());
    }
    rl_forced_update_display();
}

// --- Routing -------------------------------------------------------------------------

#[test]
fn default_bindings_stay_with_the_wrapped_mode() {
    let _lock = lock();
    let keys = || {
        vec![
            ch('a'),
            ctrl('a'),
            ctrl('k'),
            alt('f'),
            key(KeyCode::Up, KeyModifiers::NONE),
            key(KeyCode::Right, KeyModifiers::CONTROL),
            key(KeyCode::Enter, KeyModifiers::NONE),
            key(KeyCode::Backspace, KeyModifiers::NONE),
            ch('é'),
        ]
    };
    let mut mode = emacs();
    for (raw, expected) in keys().into_iter().zip(keys()) {
        assert_eq!(mode.parse_event(raw), native(vec![expected]));
    }
    // A paste is not a key sequence: the wrapped mode reads it.
    let paste = ReedlineRawEvent::try_from(Event::Paste("x".into())).unwrap();
    let expected =
        Emacs::default().parse_event(ReedlineRawEvent::try_from(Event::Paste("x".into())).unwrap());
    assert_eq!(mode.parse_event(paste), expected);
}

#[test]
fn shifted_ascii_selects_the_uppercase_plugin_binding() {
    let _lock = lock();
    let _lower = Rebind::function("a", Some(shout_line), standard_map());
    let _upper = Rebind::function("A", Some(bracket_word), standard_map());
    let mut mode = emacs();

    for c in ['a', 'A'] {
        let command = payload(mode.parse_event(key(KeyCode::Char(c), KeyModifiers::SHIFT)));
        let (status, line) = run(&command, "echo hi", 7);
        assert_eq!(status, HostCommandStatus::Continue);
        assert_eq!(line.buffer, "echo [hi]");
        assert_eq!(line.insertion_point, 9);
        assert_eq!(LAST_KEY.load(Ordering::SeqCst), i32::from(b'A'));
        assert_eq!(*SEEN_KEYSEQ.lock().unwrap(), b"A");
    }

    let command = payload(mode.parse_event(ch('a')));
    assert_eq!(run(&command, "echo hi", 7).1.buffer, "ECHO HI");
}

#[test]
fn rebound_key_runs_its_function_against_the_live_line() {
    let _lock = lock();
    let before = CALLS.load(Ordering::SeqCst);
    {
        let _bind = Rebind::function("\\C-t", Some(bracket_word), standard_map());
        let payload = payload(emacs().parse_event(ctrl('t')));

        let (status, line) = run(&payload, "echo hello", 10);
        assert_eq!(status, HostCommandStatus::Continue);
        assert_eq!(line.buffer, "echo [hello]");
        assert_eq!(
            line.insertion_point, 12,
            "point lands after the inserted `]`"
        );
        assert_eq!(line.mark, None, "an untouched mark stays unset");
        assert!(!line.on_new_line);

        assert_eq!(CALLS.load(Ordering::SeqCst), before + 1);
        assert_eq!(LAST_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(LAST_KEY.load(Ordering::SeqCst), 0x14);
        assert_eq!(*SEEN_KEYSEQ.lock().unwrap(), vec![0x14]);
        assert_eq!(LAST_EDITING_MODE.load(Ordering::SeqCst), 1, "emacs");
        let last: Option<Command> = unsafe { rl_last_func };
        assert_eq!(
            last.map(|f| f as *const () as usize),
            Some(bracket_word as Command as *const () as usize),
            "rl_last_func records the dispatched function"
        );
    }
    // Rebinding the default back hands the key to ruline again.
    assert_eq!(emacs().parse_event(ctrl('t')), native(vec![ctrl('t')]));
}

#[test]
fn multi_key_bindings_hold_their_prefix_until_the_sequence_decides() {
    let _lock = lock();
    let _bind = Rebind::function("\\C-xq", Some(shout_line), standard_map());

    let mut mode = emacs();
    assert_eq!(mode.parse_event(ctrl('x')), ReedlineEvent::Pending);
    assert!(mode.has_pending_sequence());
    let payload = payload(mode.parse_event(ch('q')));
    assert!(!mode.has_pending_sequence());
    let (status, line) = run(&payload, "make install", 4);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(line.buffer, "MAKE INSTALL");
    assert_eq!(*SEEN_KEYSEQ.lock().unwrap(), b"\x18q".to_vec());

    // The same prefix ending in an unchanged binding (`C-x C-x`,
    // exchange-point-and-mark) goes to ruline as the whole chord.
    assert_eq!(mode.parse_event(ctrl('x')), ReedlineEvent::Pending);
    assert_eq!(
        mode.parse_event(ctrl('x')),
        native(vec![ctrl('x'), ctrl('x')])
    );

    // A prefix whose wait times out is handed over as typed: the wrapped
    // mode now holds its own `C-x`, and the next key completes that chord
    // without being routed again.
    assert_eq!(mode.parse_event(ctrl('x')), ReedlineEvent::Pending);
    assert_eq!(mode.flush_pending_sequence(), native(vec![ctrl('x')]));
    let mut reference = Emacs::default();
    let _ = reference.parse_event(ctrl('x'));
    assert_eq!(
        mode.parse_event(ctrl('x')),
        reference.parse_event(ctrl('x'))
    );
}

/// The inputrc path: a named function added with `rl_add_defun` and bound
/// by a `bind` line reaches the live line like a direct binding.
#[test]
fn named_functions_bound_by_parse_and_bind_run_live() {
    let _lock = lock();
    let _restore = Rebind::save("\\C-xq", standard_map());
    unsafe {
        // `bind` lines go to the selected keymap; a vi dispatch in another
        // test may have left the vi map selected.
        rl_set_keymap(standard_map());
        assert_eq!(
            rl_add_defun(c"shout-line".as_ptr(), Some(shout_line), -1),
            0
        );
        let mut line = c"\"\\C-xq\": shout-line".to_bytes_with_nul().to_vec();
        assert_eq!(rl_parse_and_bind(line.as_mut_ptr().cast()), 0);
    }
    let mut mode = emacs();
    assert_eq!(mode.parse_event(ctrl('x')), ReedlineEvent::Pending);
    let payload = payload(mode.parse_event(ch('q')));
    let (status, line) = run(&payload, "echo hi", 7);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(line.buffer, "ECHO HI");
}

#[test]
fn macros_replay_their_keys_through_the_editor() {
    let _lock = lock();
    let _bind = Rebind::macro_text("\\C-o", c"ls -l\r", standard_map());
    let none = KeyModifiers::NONE;
    assert_eq!(
        emacs().parse_event(ctrl('o')),
        ReedlineEvent::KeySequence(vec![
            combo(none, KeyCode::Char('l')),
            combo(none, KeyCode::Char('s')),
            combo(none, KeyCode::Char(' ')),
            combo(none, KeyCode::Char('-')),
            combo(none, KeyCode::Char('l')),
            combo(none, KeyCode::Enter),
        ])
    );
}

#[test]
fn argument_and_mode_commands_become_engine_events() {
    let _lock = lock();
    {
        let _bind = Rebind::function("\\C-u", Some(rl_universal_argument), standard_map());
        assert_eq!(
            emacs().parse_event(ctrl('u')),
            ReedlineEvent::UniversalArgument
        );
    }
    {
        let _bind = Rebind::function("\\C-t", Some(rl_vi_editing_mode), standard_map());
        assert_eq!(
            emacs().parse_event(ctrl('t')),
            ReedlineEvent::SwitchMode(PromptEditMode::Vi(PromptViMode::Insert))
        );
    }
}

#[test]
fn vi_modes_read_the_vi_keymaps() {
    let _lock = lock();
    let _bind = Rebind::function("\\C-t", Some(record_keymap), vi_insert_map());
    let mut mode = AbiEditMode::new(Box::<Vi>::default());
    assert_eq!(mode.edit_mode(), PromptEditMode::Vi(PromptViMode::Insert));
    let payload = payload(mode.parse_event(ctrl('t')));
    let (status, _) = run(&payload, "", 0);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(KEYMAP_SEEN.load(Ordering::SeqCst), vi_insert_map() as usize);
    assert_eq!(LAST_EDITING_MODE.load(Ordering::SeqCst), 0, "vi");

    // In vi command mode the movement map is read, where C-t is unchanged.
    let _ = mode.parse_event(key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(mode.edit_mode(), PromptEditMode::Vi(PromptViMode::Normal));
    assert!(!matches!(
        mode.parse_event(ctrl('t')),
        ReedlineEvent::ExecuteHostCommand(_)
    ));
}

// --- Dispatch -------------------------------------------------------------------------

#[test]
fn bound_functions_get_the_argument_and_can_accept_or_end_input() {
    let _lock = lock();
    {
        let _bind = Rebind::function("\\C-t", Some(accept_line_now), standard_map());
        let payload = payload(emacs().parse_event(ctrl('t')));
        let (status, line) = run_with_count(&payload, "ls", 2, -3, true);
        assert_eq!(status, HostCommandStatus::Accept);
        assert_eq!(line.buffer, "ls");
        assert_eq!(LAST_COUNT.load(Ordering::SeqCst), -3);
        assert_eq!(LAST_NUMERIC_ARG.load(Ordering::SeqCst), 3);
        assert_eq!(LAST_EXPLICIT_ARG.load(Ordering::SeqCst), 1);
        assert_eq!(unsafe { rl_numeric_arg }, 1, "the argument is spent");
    }
    {
        let _bind = Rebind::function("\\C-t", Some(end_of_input), standard_map());
        let payload = payload(emacs().parse_event(ctrl('t')));
        let (status, _) = run(&payload, "half", 4);
        assert_eq!(status, HostCommandStatus::EndOfFile);
    }
}

#[test]
fn pushed_back_input_is_replayed_as_keys() {
    let _lock = lock();
    let _bind = Rebind::function("\\C-t", Some(push_back_keys), standard_map());
    let payload = payload(emacs().parse_event(ctrl('t')));
    let (status, line) = run(&payload, "", 0);
    assert_eq!(status, HostCommandStatus::Continue);
    let none = KeyModifiers::NONE;
    assert_eq!(
        line.replay,
        vec![
            combo(none, KeyCode::Char('x')),
            combo(none, KeyCode::Char('y'))
        ]
    );
    assert_eq!(unsafe { rl_pending_input }, 0, "the input was taken over");
}

#[test]
fn mark_point_and_output_round_trip() {
    let _lock = lock();
    let _bind = Rebind::function("\\C-t", Some(mark_and_report), standard_map());
    let payload = payload(emacs().parse_event(ctrl('t')));
    // "héllo wörld": point after "hé" (byte 3).
    let (status, line) = run(&payload, "héllo wörld", 3);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(line.buffer, "héllo wörld");
    assert_eq!(line.insertion_point, "héllo wörld".len());
    assert_eq!(line.mark, Some(1));
    assert!(
        line.on_new_line,
        "rl_on_new_line asks for a fresh prompt under the output"
    );
}

#[test]
fn multibyte_and_invalid_text_cross_the_boundary() {
    let _lock = lock();
    {
        let _bind = Rebind::function("\\C-t", Some(insert_arrow), standard_map());
        let payload = payload(emacs().parse_event(ctrl('t')));
        let (_, line) = run(&payload, "a b", 1);
        assert_eq!(line.buffer, "a→ b");
        assert_eq!(line.insertion_point, 1 + "→".len());
    }
    {
        let _bind = Rebind::function("\\C-t", Some(insert_raw_byte), standard_map());
        let payload = payload(emacs().parse_event(ctrl('t')));
        let (_, line) = run(&payload, "ab", 1);
        assert_eq!(line.buffer, "a\u{fffd}b");
        assert_eq!(line.insertion_point, 1 + '\u{fffd}'.len_utf8());
    }
}

#[test]
fn region_and_yank_share_the_line_edit_path_but_plugins_do_not() {
    let _lock = lock();
    let _kill = Rebind::function("\\C-t", Some(rl_kill_region), standard_map());
    let _yank = Rebind::function("\\C-o", Some(rl_yank), standard_map());
    let _plugin = Rebind::function("\\C-k", Some(accept_line_now), standard_map());
    let mut handler = AbiCommandHandler::new();
    let mut mode = emacs();
    let mut edit = |key, line: &mut HostLine| {
        let command = payload(mode.parse_event(ctrl(key)));
        let invocation = HostInvocation {
            command: &command,
            count: 1,
            explicit_count: false,
        };
        handler.try_edit(&invocation, line)
    };
    let mut line = HostLine {
        buffer: "xéy".into(),
        insertion_point: 1,
        mark: Some(3),
        ..HostLine::default()
    };
    assert_eq!(edit('t', &mut line), Some(3));
    assert_eq!(line.buffer, "xy");
    assert_eq!(line.insertion_point, 1);
    assert_eq!(edit('o', &mut line), Some(1));
    assert_eq!(line.buffer, "xéy");
    assert_eq!(line.insertion_point, 3);
    assert_eq!(line.mark, Some(1));
    let calls = CALLS.load(Ordering::SeqCst);
    assert_eq!(edit('k', &mut line), None);
    assert_eq!(CALLS.load(Ordering::SeqCst), calls);
}

#[test]
fn foreign_and_forged_payloads_are_declined() {
    let _lock = lock();
    let (status, line) = run("bind -x payload", "keep", 4);
    assert_eq!(status, HostCommandStatus::Declined);
    assert_eq!(line.buffer, "keep");
    // Names a keymap the bridge never dispatched from.
    let (status, _) = run("readline-abi/dispatch:dead0:14", "keep", 4);
    assert_eq!(status, HostCommandStatus::Declined);

    // A fallback handler gets the host's own payloads.
    struct Fallback(Arc<AtomicUsize>);
    impl HostCommandHandler for Fallback {
        fn run(&mut self, _: &HostInvocation<'_>, line: &mut HostLine) -> HostCommandStatus {
            self.0.fetch_add(1, Ordering::SeqCst);
            line.buffer.push('!');
            HostCommandStatus::Continue
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let mut handler = AbiCommandHandler::new().with_fallback(Box::new(Fallback(calls.clone())));
    let mut line = HostLine::default();
    let invocation = HostInvocation {
        command: "bind -x payload",
        count: 1,
        explicit_count: false,
    };
    assert_eq!(
        handler.run(&invocation, &mut line),
        HostCommandStatus::Continue
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(line.buffer, "!");
}

// --- Completion ----------------------------------------------------------------------

struct CompletionHooks;

impl CompletionHooks {
    fn install() -> Self {
        unsafe {
            rl_attempted_completion_function = Some(git_completion);
            rl_completion_display_matches_hook = Some(record_matches);
        }
        CompletionHooks
    }
}

impl Drop for CompletionHooks {
    fn drop(&mut self) {
        unsafe {
            rl_attempted_completion_function = None;
            rl_completion_display_matches_hook = None;
        }
    }
}

#[test]
fn completion_keys_follow_the_routing_policy() {
    let _lock = lock();
    let tab = || key(KeyCode::Tab, KeyModifiers::NONE);

    // No hooks: the wrapped mode completes with the host's completer.
    assert_eq!(emacs().parse_event(tab()), native(vec![tab()]));
    let mut forced = emacs().with_completion(CompletionRouting::Abi);
    assert!(matches!(
        forced.parse_event(tab()),
        ReedlineEvent::ExecuteHostCommand(_)
    ));

    let _hooks = CompletionHooks::install();
    assert!(matches!(
        emacs().parse_event(tab()),
        ReedlineEvent::ExecuteHostCommand(_)
    ));
    // M-? (possible-completions) is a completion command too.
    assert!(matches!(
        emacs().parse_event(alt('?')),
        ReedlineEvent::ExecuteHostCommand(_)
    ));
    let mut native_mode = emacs().with_completion(CompletionRouting::Native);
    assert_eq!(native_mode.parse_event(tab()), native(vec![tab()]));
}

#[test]
fn rl_attempted_completion_function_completes_the_live_line() {
    let _lock = lock();
    let _hooks = CompletionHooks::install();
    // A TAB dispatched by an earlier test would make this first TAB a
    // second one, which lists instead of completing.
    unsafe { rl_last_func = None };
    let tab = payload(emacs().parse_event(key(KeyCode::Tab, KeyModifiers::NONE)));

    // One match: inserted with the append character.
    let (status, line) = run(&tab, "git com", 7);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(COMPLETION_START.load(Ordering::SeqCst), 4);
    assert_eq!(line.buffer, "git commit ");
    assert_eq!(line.insertion_point, line.buffer.len());

    // Two matches: the common prefix is inserted ...
    let (_, line) = run(&tab, "git ch", 6);
    assert_eq!(line.buffer, "git che");
    // ... a second TAB that changes nothing more ...
    let (_, line) = run(&tab, &line.buffer, line.insertion_point);
    assert_eq!(line.buffer, "git che");
    assert!(DISPLAYED.lock().unwrap().is_empty());
    // ... and the next one lists the matches through the display hook, whose
    // `rl_forced_update_display` moves the prompt under the listing.
    let (_, line) = run(&tab, &line.buffer, line.insertion_point);
    assert_eq!(line.buffer, "git che");
    assert_eq!(
        *DISPLAYED.lock().unwrap(),
        vec!["che", "checkout", "cherry-pick"]
    );
    assert!(line.on_new_line);
    DISPLAYED.lock().unwrap().clear();
}

/// A generator alone (`rl_completion_entry_function`, no attempted-completion
/// hook) both routes TAB and completes the word at point.
#[test]
fn rl_completion_entry_function_alone_completes_the_live_line() {
    let _lock = lock();
    unsafe {
        rl_completion_entry_function = Some(git_generator);
        rl_last_func = None;
    }
    let routed = emacs().parse_event(key(KeyCode::Tab, KeyModifiers::NONE));
    let (status, line) = run(&payload(routed), "git check", 9);
    unsafe { rl_completion_entry_function = None };
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(line.buffer, "git checkout ");
}

// --- Line start, history, suspended commands ----------------------------------

unsafe extern "C" fn prefill() -> c_int {
    rl_insert_text(c"preset".as_ptr());
    rl_point = 3;
    // Painting is the editor's job while it is live: nothing is written.
    rl_redisplay();
    0
}

#[test]
fn line_start_hooks_seed_the_editor() {
    let _lock = lock();
    let mut editor = Reedline::create();
    unsafe { rl_pre_input_hook = Some(prefill) };
    live::run_line_start_hooks(&mut editor);
    unsafe { rl_pre_input_hook = None };
    assert_eq!(editor.current_buffer_contents(), "preset");
    assert_eq!(editor.current_insertion_point(), 3);
}

#[test]
fn history_snapshot_recalls_add_history_entries() {
    let _lock = lock();
    unsafe {
        clear_history();
        add_history(c"first".as_ptr());
        add_history(c"second".as_ptr());
    }
    let history = live::history_snapshot();
    let lines: Vec<String> = history
        .search(SearchQuery::everything(SearchDirection::Forward, None))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect();
    assert_eq!(lines, vec!["first", "second"]);
    unsafe { clear_history() };
}

#[test]
fn suspended_commands_run_against_the_editor_line() {
    let _lock = lock();
    let _bind = Rebind::function("\\C-t", Some(shout_line), standard_map());
    let payload = payload(emacs().parse_event(ctrl('t')));
    let mut editor = Reedline::create();
    editor.run_edit_commands(&[ruline::EditCommand::InsertString("quiet".into())]);
    let status = live::run_suspended_command(&mut editor, &payload);
    assert_eq!(status, HostCommandStatus::Continue);
    assert_eq!(editor.current_buffer_contents(), "QUIET");
}
