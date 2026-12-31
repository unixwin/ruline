//! Live bridge: run GNU readline plugins against a ruline editor.
//!
//! The rest of this crate is the standalone ABI: keymaps, the line buffer,
//! completion and history the way GNU exports them.  This module connects
//! that state to a live [`ruline::Reedline`], so a plugin that binds keys
//! (`rl_bind_key`, `rl_bind_keyseq`, `rl_generic_bind`, a `bind` line naming
//! an `rl_add_defun` function), edits the line from a bound function
//! (`rl_line_buffer`, `rl_point`, `rl_mark`, `rl_insert_text`,
//! `rl_delete_text`, `rl_done`) or completes through
//! `rl_attempted_completion_function` drives the editor the user types in.
//!
//! * [`AbiEditMode`] wraps the host's [`EditMode`].  Each key is looked up in
//!   the ABI keymap GNU would read it in (the emacs map, or the vi insertion
//!   or movement map for the wrapped mode's state).  A key whose binding is
//!   still GNU's default goes to the wrapped mode, which implements the
//!   defaults natively. Blocking Emacs readline also routes default kills
//!   and yanks through the ABI so they share the ring with C callers.
//!   A key the application rebound becomes a host command
//!   (a macro becomes replayed keys, and the argument and editing-mode
//!   commands become the engine's own events).
//! * [`AbiCommandHandler`] runs those host commands synchronously through
//!   ruline's [`HostCommandHandler`] seam: it mirrors the editor line into
//!   `rl_line_buffer`/`rl_point`/`rl_end`/`rl_mark`, calls the bound
//!   function the way `_rl_dispatch_subseq` does, and hands the edited line,
//!   `rl_done`, `rl_on_new_line` and pushed-back input back to the engine.
//! * [`run_line_start_hooks`] runs `rl_startup_hook`/`rl_pre_input_hook` and
//!   seeds the editor with what they inserted; [`history_snapshot`] gives the
//!   editor the entries the application added with `add_history`.
//!
//! `readline()` is built from these pieces; a host that embeds ruline
//! (niubash) installs the same ones on its own editor.
//!
//! While ABI code runs for a live editor, ruline owns the screen: the default
//! `rl_redisplay` defers to the engine's repaint after the command, and
//! `rl_on_new_line` (which `rl_forced_update_display` and the completion
//! listings call) tells the engine the prompt moved below printed output.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyModifiers};
use ruline::{
    EditCommand, EditMode, Emacs, EventStatus, FileBackedHistory, History, HistoryItem,
    HostCommandHandler, HostCommandStatus, HostInvocation, HostLine, KeyCombination,
    PromptEditMode, PromptViMode, Reedline, ReedlineEvent, ReedlineRawEvent, Vi, ViCommandOutcome,
    HISTORY_SIZE,
};

use crate::keymap::{self, KeyResolution, Keymap, KeymapEntry, ISFUNC, ISMACR};
use crate::state;
use crate::terminal;

type Command = unsafe extern "C" fn(c_int, c_int) -> c_int;

const ESC: u8 = 0x1b;

/// Longest run of pushed-back input taken from one command; GNU's typeahead
/// buffer is 511 bytes and a macro nests at most 16 levels.
const MAX_PUSHED_INPUT: usize = 4096;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// --- Live scope ------------------------------------------------------------

static LIVE_DEPTH: AtomicUsize = AtomicUsize::new(0);
static ON_NEW_LINE: AtomicBool = AtomicBool::new(false);
static REDISPLAY: AtomicBool = AtomicBool::new(false);

/// Whether ABI code is running on behalf of a live ruline editor, which owns
/// the screen: the default redisplay then defers to the editor's repaint.
pub(crate) fn is_active() -> bool {
    LIVE_DEPTH.load(Ordering::SeqCst) > 0
}

/// `rl_on_new_line` while live: the next repaint starts a fresh prompt under
/// whatever the command printed.
pub(crate) fn note_on_new_line() {
    ON_NEW_LINE.store(true, Ordering::SeqCst);
}

/// The default `rl_redisplay` while live: the editor repaints instead.
pub(crate) fn note_redisplay() {
    REDISPLAY.store(true, Ordering::SeqCst);
}

fn take_on_new_line() -> bool {
    ON_NEW_LINE.swap(false, Ordering::SeqCst)
}

fn take_redisplay() -> bool {
    REDISPLAY.swap(false, Ordering::SeqCst)
}

/// Marks the span in which ABI code runs for a live editor.  Scopes nest.
pub(crate) struct LiveScope(());

impl LiveScope {
    pub(crate) fn enter() -> Self {
        LIVE_DEPTH.fetch_add(1, Ordering::SeqCst);
        LiveScope(())
    }
}

impl Drop for LiveScope {
    fn drop(&mut self) {
        LIVE_DEPTH.fetch_sub(1, Ordering::SeqCst);
    }
}

// --- Keys as terminal bytes --------------------------------------------------

/// The bytes a terminal sends for a key, the form GNU's keymaps are indexed
/// by: control characters for `Ctrl` chords, an ESC prefix for `Alt` (GNU's
/// meta-prefixed spelling), and the xterm/VT sequences readline binds for the
/// editing keys (`\e[A`, `\e[3~`, `\e[1;5C` for `Ctrl+Right`, ...).
///
/// `None` for a key no terminal byte sequence names (media keys, a bare
/// modifier, a `Ctrl` chord with no control character).
pub fn key_bytes(code: KeyCode, modifiers: KeyModifiers) -> Option<Vec<u8>> {
    let control = modifiers.contains(KeyModifiers::CONTROL);
    let mut bytes = match code {
        KeyCode::Char(c) if control => vec![control_byte(c)?],
        // Match the editor's Shift+a spelling of A before looking up a plugin binding.
        KeyCode::Char(c) if modifiers == KeyModifiers::SHIFT && c.is_ascii_lowercase() => {
            vec![c.to_ascii_uppercase() as u8]
        }
        KeyCode::Char(c) => {
            let mut buffer = [0u8; 4];
            c.encode_utf8(&mut buffer).as_bytes().to_vec()
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::Backspace if control => vec![0x08],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![ESC],
        KeyCode::BackTab => return Some(b"\x1b[Z".to_vec()),
        KeyCode::Up => return Some(csi_letter(b'A', modifiers)),
        KeyCode::Down => return Some(csi_letter(b'B', modifiers)),
        KeyCode::Right => return Some(csi_letter(b'C', modifiers)),
        KeyCode::Left => return Some(csi_letter(b'D', modifiers)),
        KeyCode::Home => return Some(csi_letter(b'H', modifiers)),
        KeyCode::End => return Some(csi_letter(b'F', modifiers)),
        KeyCode::Insert => return Some(csi_tilde(2, modifiers)),
        KeyCode::Delete => return Some(csi_tilde(3, modifiers)),
        KeyCode::PageUp => return Some(csi_tilde(5, modifiers)),
        KeyCode::PageDown => return Some(csi_tilde(6, modifiers)),
        KeyCode::F(number @ 1..=4) => {
            let letter = b'P' + (number - 1);
            return Some(match xterm_modifier(modifiers) {
                Some(modifier) => format!("\x1b[1;{modifier}{}", letter as char).into_bytes(),
                None => vec![ESC, b'O', letter],
            });
        }
        KeyCode::F(number) => {
            let code = match number {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return None,
            };
            return Some(csi_tilde(code, modifiers));
        }
        _ => return None,
    };
    if modifiers.contains(KeyModifiers::ALT) {
        bytes.insert(0, ESC);
    }
    Some(bytes)
}

/// The control character a `Ctrl` chord produces, including the spellings
/// crossterm reports for the bytes that have no letter (`Ctrl+'4'..'7'` for
/// 0x1c-0x1f, `Ctrl+' '` for NUL).
fn control_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        '@' | ' ' | '2' => 0x00,
        '[' | '3' => ESC,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '7' | '/' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// xterm's modifier parameter: 1 plus Shift=1, Alt=2, Control=4.
fn xterm_modifier(modifiers: KeyModifiers) -> Option<u8> {
    let mut value = 0;
    if modifiers.contains(KeyModifiers::SHIFT) {
        value += 1;
    }
    if modifiers.contains(KeyModifiers::ALT) {
        value += 2;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        value += 4;
    }
    (value > 0).then_some(value + 1)
}

fn csi_letter(letter: u8, modifiers: KeyModifiers) -> Vec<u8> {
    match xterm_modifier(modifiers) {
        Some(modifier) => format!("\x1b[1;{modifier}{}", letter as char).into_bytes(),
        None => vec![ESC, b'[', letter],
    }
}

fn csi_tilde(code: u8, modifiers: KeyModifiers) -> Vec<u8> {
    match xterm_modifier(modifiers) {
        Some(modifier) => format!("\x1b[{code};{modifier}~").into_bytes(),
        None => format!("\x1b[{code}~").into_bytes(),
    }
}

fn combination(modifier: KeyModifiers, key_code: KeyCode) -> KeyCombination {
    KeyCombination { modifier, key_code }
}

/// Split terminal input into the keys ruline reads: the inverse of
/// [`key_bytes`].  A GNU macro body and input a command pushes back
/// (`rl_execute_next`, `rl_stuff_char`) are bytes; replaying them through the
/// editor's keymap needs keys.  ESC before a key is that key with `Alt`
/// (GNU's meta prefix), the editing-key sequences are their keys, and bytes
/// that are not UTF-8 are read as Latin-1 characters.
pub fn bytes_to_keys(bytes: &[u8]) -> Vec<KeyCombination> {
    let mut keys = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (key, used) = decode_key(rest);
        keys.extend(key);
        rest = &rest[used.clamp(1, rest.len())..];
    }
    keys
}

fn decode_key(bytes: &[u8]) -> (Option<KeyCombination>, usize) {
    let first = bytes[0];
    if first == ESC {
        if let Some(decoded) = decode_escape_sequence(bytes) {
            return (Some(decoded.0), decoded.1);
        }
        if bytes.len() > 1 {
            let (key, used) = decode_key(&bytes[1..]);
            let key = key.map(|mut key| {
                key.modifier |= KeyModifiers::ALT;
                key
            });
            return (key, used + 1);
        }
        return (Some(combination(KeyModifiers::NONE, KeyCode::Esc)), 1);
    }
    let key = match first {
        b'\r' => combination(KeyModifiers::NONE, KeyCode::Enter),
        b'\t' => combination(KeyModifiers::NONE, KeyCode::Tab),
        0x7f => combination(KeyModifiers::NONE, KeyCode::Backspace),
        0x00 => combination(KeyModifiers::CONTROL, KeyCode::Char(' ')),
        0x01..=0x1a => combination(
            KeyModifiers::CONTROL,
            KeyCode::Char(char::from(first - 1 + b'a')),
        ),
        0x1c => combination(KeyModifiers::CONTROL, KeyCode::Char('\\')),
        0x1d => combination(KeyModifiers::CONTROL, KeyCode::Char(']')),
        0x1e => combination(KeyModifiers::CONTROL, KeyCode::Char('^')),
        0x1f => combination(KeyModifiers::CONTROL, KeyCode::Char('_')),
        _ => {
            let width = match first {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 1,
            };
            let decoded = bytes
                .get(..width)
                .and_then(|chunk| std::str::from_utf8(chunk).ok())
                .and_then(|text| text.chars().next());
            return match decoded {
                Some(c) => (
                    Some(combination(KeyModifiers::NONE, KeyCode::Char(c))),
                    width,
                ),
                None => (
                    Some(combination(
                        KeyModifiers::NONE,
                        KeyCode::Char(char::from(first)),
                    )),
                    1,
                ),
            };
        }
    };
    (Some(key), 1)
}

/// The editing-key sequences [`key_bytes`] produces, read back.
fn decode_escape_sequence(bytes: &[u8]) -> Option<(KeyCombination, usize)> {
    match *bytes.get(1)? {
        b'O' => {
            let code = match *bytes.get(2)? {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                b'P' => KeyCode::F(1),
                b'Q' => KeyCode::F(2),
                b'R' => KeyCode::F(3),
                b'S' => KeyCode::F(4),
                _ => return None,
            };
            Some((combination(KeyModifiers::NONE, code), 3))
        }
        b'[' => {
            let rest = &bytes[2..];
            let end = rest.iter().position(|byte| (0x40..=0x7e).contains(byte))?;
            let parameters = std::str::from_utf8(&rest[..end]).ok()?;
            let mut fields = parameters.split(';');
            let number = fields.next().and_then(|field| field.parse::<u8>().ok());
            let modifier = fields
                .next()
                .and_then(|field| field.parse::<u8>().ok())
                .map(modifiers_from_xterm)
                .unwrap_or(KeyModifiers::NONE);
            let code = match rest[end] {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                b'P' => KeyCode::F(1),
                b'Q' => KeyCode::F(2),
                b'R' => KeyCode::F(3),
                b'S' => KeyCode::F(4),
                b'Z' => return Some((combination(KeyModifiers::SHIFT, KeyCode::BackTab), end + 3)),
                b'~' => match number? {
                    1 | 7 => KeyCode::Home,
                    2 => KeyCode::Insert,
                    3 => KeyCode::Delete,
                    4 | 8 => KeyCode::End,
                    5 => KeyCode::PageUp,
                    6 => KeyCode::PageDown,
                    15 => KeyCode::F(5),
                    17 => KeyCode::F(6),
                    18 => KeyCode::F(7),
                    19 => KeyCode::F(8),
                    20 => KeyCode::F(9),
                    21 => KeyCode::F(10),
                    23 => KeyCode::F(11),
                    24 => KeyCode::F(12),
                    _ => return None,
                },
                _ => return None,
            };
            Some((combination(modifier, code), end + 3))
        }
        _ => None,
    }
}

fn modifiers_from_xterm(parameter: u8) -> KeyModifiers {
    let bits = parameter.saturating_sub(1);
    let mut modifiers = KeyModifiers::NONE;
    if bits & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    modifiers
}

// --- Dispatch commands -----------------------------------------------------

const DISPATCH_PREFIX: &str = "readline-abi/dispatch:";

/// Keymaps [`AbiEditMode`] has started a lookup from.  A dispatch command
/// names its keymap by address, so only these are accepted back: a payload
/// typed into some other binding can never make the handler walk memory
/// that is not a keymap.
static DISPATCH_KEYMAPS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn register_dispatch_keymap(map: Keymap) {
    let mut maps = lock(&DISPATCH_KEYMAPS);
    if !maps.contains(&(map as usize)) {
        maps.push(map as usize);
    }
}

/// A key sequence to dispatch through a keymap, carried in an
/// [`ExecuteHostCommand`](ReedlineEvent::ExecuteHostCommand) payload.
struct DispatchTarget {
    map: usize,
    keys: Vec<u8>,
    // The engine parses a batch before executing it. Carry the last
    // intervening native command to the point of dispatch, so typeahead
    // can't join two kills across an insert or invalidate an earlier pop.
    previous_native: Option<Vec<u8>>,
}

impl DispatchTarget {
    fn encode(&self) -> String {
        let mut payload = format!("{DISPATCH_PREFIX}{:x}:", self.map);
        for byte in &self.keys {
            payload.push_str(&format!("{byte:02x}"));
        }
        if let Some(previous) = &self.previous_native {
            payload.push(':');
            for byte in previous {
                payload.push_str(&format!("{byte:02x}"));
            }
        }
        payload
    }

    fn decode(command: &str) -> Option<Self> {
        let (map, keys) = command.strip_prefix(DISPATCH_PREFIX)?.split_once(':')?;
        let map = usize::from_str_radix(map, 16).ok()?;
        if !lock(&DISPATCH_KEYMAPS).contains(&map) {
            return None;
        }
        let decode_keys = |s: &str| {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
                .collect::<Option<Vec<u8>>>()
        };
        let (keys, previous_native) = match keys.split_once(':') {
            Some((keys, previous)) => (keys, Some(decode_keys(previous)?)),
            None => (keys, None),
        };
        if keys.is_empty() {
            return None;
        }
        Some(DispatchTarget {
            map,
            keys: decode_keys(keys)?,
            previous_native,
        })
    }

    fn keymap(&self) -> Keymap {
        self.map as Keymap
    }
}

/// Whether a host-command payload is a key the live bridge dispatches.
pub fn is_dispatch_command(command: &str) -> bool {
    command.starts_with(DISPATCH_PREFIX)
}

// --- The routing edit mode ---------------------------------------------------

/// Which completion keys run GNU's completion through the ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompletionRouting {
    /// Completion keys at their default bindings stay with the wrapped mode,
    /// which completes through the host's own completer.
    Native,
    /// Completion keys always run GNU's commands (`rl_complete`,
    /// `rl_possible_completions`, `rl_insert_completions`, the menu
    /// completers), so the application's completion hooks, word-break
    /// characters, quoting and match listing all apply.  `readline()` uses
    /// this: a C program's completion lives entirely in those hooks.
    Abi,
    /// GNU's completion runs while the application has installed
    /// `rl_attempted_completion_function` or `rl_completion_entry_function`,
    /// and the wrapped mode completes otherwise.
    #[default]
    WhenHooked,
}

/// An [`EditMode`] that routes keys an application rebound through the GNU
/// readline ABI keymaps and hands every other key to the wrapped mode.
///
/// Each key is translated to the bytes a terminal sends for it
/// ([`key_bytes`]) and looked up from the keymap GNU would read it in: the
/// selected emacs keymap, or the vi insertion or movement keymap for the
/// wrapped vi mode's state.  The binding found is compared with the binding
/// the same keys had when the keymaps were initialized:
///
/// * unchanged — except for ABI-routed completion and blocking Emacs
///   kill-ring commands, the key goes to the wrapped mode, which implements GNU's
///   default natively (and `rl_last_func` records the default command, as
///   GNU's dispatcher would);
/// * a rebound function — an `ExecuteHostCommand` that [`AbiCommandHandler`]
///   runs against the live line;
/// * a macro — its text, replayed as keys ([`ReedlineEvent::KeySequence`]);
/// * `universal-argument`, `digit-argument`, `emacs-editing-mode` and
///   `vi-editing-mode` — the engine's own argument and mode-switch events,
///   since the state those commands change is the editor's;
/// * a prefix of changed bindings (the `C-x` of a new `C-x C-u`) — held
///   until the rest of the sequence arrives, then dispatched or, when the
///   sequence turned out to be unchanged, handed to the wrapped mode whole.
///
/// Keys that are not part of a key sequence (a paste, a resize, mouse
/// input) and every key while the wrapped mode is collecting a sequence of
/// its own go to the wrapped mode.  Helix and custom modes have no GNU
/// keymap and are never routed.
pub struct AbiEditMode {
    inner: Box<dyn EditMode>,
    completion: CompletionRouting,
    pending: Option<PendingKeys>,
    // Only blocking readline's Emacs editor uses the process-wide C ring.
    // Embedded editors keep their own native bindings and clipboard.
    abi_kills: bool,
    previous_native: Option<Vec<u8>>,
}

/// A prefix of changed bindings held until the next key decides it.
struct PendingKeys {
    map: usize,
    keys: Vec<u8>,
    events: Vec<ReedlineRawEvent>,
}

enum Route {
    Native,
    Hold,
    Dispatch,
    Event(ReedlineEvent),
}

impl AbiEditMode {
    /// Route the ABI-rebound keys of `inner`, completing natively until the
    /// application installs completion hooks ([`CompletionRouting::WhenHooked`]).
    pub fn new(inner: Box<dyn EditMode>) -> Self {
        AbiEditMode {
            inner,
            completion: CompletionRouting::default(),
            pending: None,
            abi_kills: false,
            previous_native: None,
        }
    }

    fn blocking_emacs() -> Self {
        Self {
            abi_kills: true,
            completion: CompletionRouting::Abi,
            ..Self::new(Box::<Emacs>::default())
        }
    }

    /// Choose which completion keys run GNU's completion.
    #[must_use]
    pub fn with_completion(mut self, completion: CompletionRouting) -> Self {
        self.completion = completion;
        self
    }

    /// The keymap GNU reads a key in for the wrapped mode's current state.
    fn dispatch_keymap(&self) -> Option<Keymap> {
        let map = match self.inner.edit_mode() {
            PromptEditMode::Default | PromptEditMode::Emacs => keymap::emacs_dispatch_keymap(),
            PromptEditMode::Vi(PromptViMode::Insert) => keymap::vi_dispatch_keymap(false),
            PromptEditMode::Vi(PromptViMode::Normal) => keymap::vi_dispatch_keymap(true),
            _ => return None,
        };
        register_dispatch_keymap(map);
        Some(map)
    }

    fn completion_through_abi(&self) -> bool {
        match self.completion {
            CompletionRouting::Native => false,
            CompletionRouting::Abi => true,
            CompletionRouting::WhenHooked => completion_hooks_installed(),
        }
    }

    fn route(&self, map: Keymap, keys: &[u8]) -> Route {
        let pristine =
            keymap::pristine_keymap(map).map(|copy| keymap::resolve_key_sequence(copy, keys));
        match keymap::resolve_key_sequence(map, keys) {
            KeyResolution::Binding { entry, .. } => {
                let unchanged = matches!(
                    pristine,
                    Some(KeyResolution::Binding { entry: default, .. })
                        if keymap::entries_equal(entry, default)
                );
                let completion = entry.r#type == ISFUNC && is_completion_command(entry.function);
                if self.abi_kills && entry.r#type == ISFUNC && is_ring_command(entry.function) {
                    return Route::Dispatch;
                }
                if unchanged && !(completion && self.completion_through_abi()) {
                    if !self.abi_kills {
                        note_native_command(entry);
                    }
                    return Route::Native;
                }
                if entry.r#type == ISMACR {
                    return Route::Event(ReedlineEvent::KeySequence(bytes_to_keys(&macro_text(
                        entry,
                    ))));
                }
                match native_equivalent(entry, keys) {
                    Some(event) => Route::Event(event),
                    None => Route::Dispatch,
                }
            }
            KeyResolution::Prefix(child) => {
                let unchanged = matches!(
                    pristine,
                    Some(KeyResolution::Prefix(default)) if keymap::keymaps_equal(child, default)
                );
                // Resolve C-x DEL and C-x C-x here even in a pristine map.
                if unchanged && !(self.abi_kills && keys == b"\x18") {
                    Route::Native
                } else {
                    Route::Hold
                }
            }
            KeyResolution::Mismatch => Route::Native,
        }
    }

    /// Hand `events` to the wrapped mode, in order.
    fn deliver(&mut self, events: Vec<ReedlineRawEvent>) -> ReedlineEvent {
        let mut parsed: Vec<ReedlineEvent> = events
            .into_iter()
            .map(|event| self.inner.parse_event(event))
            .collect();
        if parsed.len() > 1 {
            ReedlineEvent::Multiple(parsed)
        } else {
            parsed.pop().unwrap_or(ReedlineEvent::None)
        }
    }

    /// Release a held prefix (and `extra`) to the wrapped mode.
    fn release(&mut self, extra: Option<ReedlineRawEvent>) -> ReedlineEvent {
        let mut events = self
            .pending
            .take()
            .map(|pending| pending.events)
            .unwrap_or_default();
        events.extend(extra);
        self.deliver(events)
    }
}

impl EditMode for AbiEditMode {
    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        let event = Event::from(event);
        let bytes = match &event {
            Event::Key(key) => key_bytes(key.code, key.modifiers),
            _ => None,
        };
        let paste = matches!(event, Event::Paste(_));
        let Ok(raw) = ReedlineRawEvent::try_from(event) else {
            // Only a key release is refused, and the engine never passes one.
            return ReedlineEvent::None;
        };
        let Some(bytes) = bytes else {
            if self.abi_kills && paste {
                self.previous_native = Some(Vec::new());
            }
            return self.release(Some(raw));
        };

        let (map, mut keys, mut events) = match self.pending.take() {
            Some(pending) => (pending.map, pending.keys, pending.events),
            None => {
                // The wrapped mode is in the middle of a sequence of its own
                // (an emacs `C-x` chord, a vi multi-key binding): the key
                // belongs to it.
                if self.inner.has_pending_sequence() {
                    return self.inner.parse_event(raw);
                }
                match self.dispatch_keymap() {
                    Some(map) => (map as usize, Vec::new(), Vec::new()),
                    None => return self.inner.parse_event(raw),
                }
            }
        };
        keys.extend_from_slice(&bytes);
        events.push(raw);

        match self.route(map as Keymap, &keys) {
            Route::Native => {
                let event = self.deliver(events);
                if self.abi_kills
                    && !matches!(
                        event,
                        ReedlineEvent::DigitArgument(_)
                            | ReedlineEvent::UniversalArgument
                            | ReedlineEvent::Pending
                    )
                {
                    self.previous_native = Some(keys);
                }
                event
            }
            Route::Hold => {
                self.pending = Some(PendingKeys { map, keys, events });
                ReedlineEvent::Pending
            }
            Route::Dispatch => ReedlineEvent::ExecuteHostCommand(
                DispatchTarget {
                    map,
                    keys,
                    previous_native: self.previous_native.take(),
                }
                .encode(),
            ),
            Route::Event(event) => event,
        }
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.inner.edit_mode()
    }

    fn handle_mode_specific_event(&mut self, event: ReedlineEvent) -> EventStatus {
        let status = self.inner.handle_mode_specific_event(event);
        if status == EventStatus::Handled {
            // A switch moved the wrapped machine; a prefix read in the old
            // state's keymap does not continue in the new one.
            self.pending = None;
        }
        status
    }

    fn note_edit_outcome(&mut self, commands: &[EditCommand], status: EventStatus) {
        self.inner.note_edit_outcome(commands, status);
    }

    fn has_pending_sequence(&self) -> bool {
        self.pending.is_some() || self.inner.has_pending_sequence()
    }

    fn reset_pending_sequence(&mut self) {
        self.pending = None;
        self.inner.reset_pending_sequence();
    }

    fn flush_pending_sequence(&mut self) -> ReedlineEvent {
        if self.pending.is_some() {
            // The keyseq timeout ran out on a held prefix: the keys were
            // typed on their own, so the wrapped mode reads them as such.
            return self.release(None);
        }
        self.inner.flush_pending_sequence()
    }

    fn vi_command_char(&mut self, c: char) -> ViCommandOutcome {
        self.inner.vi_command_char(c)
    }

    fn vi_command_pending(&self) -> bool {
        self.inner.vi_command_pending()
    }

    fn vi_command_abort(&mut self) {
        self.inner.vi_command_abort();
    }
}

fn completion_hooks_installed() -> bool {
    // SAFETY: plain reads of function-pointer globals the application writes.
    unsafe {
        ptr::addr_of!(crate::completion::rl_attempted_completion_function)
            .read()
            .is_some()
            || ptr::addr_of!(crate::completion::rl_completion_entry_function)
                .read()
                .is_some()
    }
}

fn address(function: Command) -> *mut c_void {
    function as *const () as *mut c_void
}

/// The default Emacs keys must use the same kill slots, mark and
/// last-function gate as bound region commands and calls from plugins.
fn is_ring_command(function: *mut c_void) -> bool {
    use crate::editing as edit;
    let commands: &[Command] = &[
        edit::rl_kill_line,
        edit::rl_backward_kill_line,
        edit::rl_kill_full_line,
        edit::rl_unix_line_discard,
        edit::rl_kill_word,
        edit::rl_backward_kill_word,
        edit::rl_unix_word_rubout,
        edit::rl_unix_filename_rubout,
        edit::rl_kill_region,
        edit::rl_copy_region_to_kill,
        edit::rl_copy_forward_word,
        edit::rl_copy_backward_word,
        edit::rl_yank,
        edit::rl_yank_pop,
        edit::rl_exchange_point_and_mark,
    ];
    commands.iter().any(|command| address(*command) == function)
}

/// GNU's completion commands: with completion routed through the ABI these
/// run even at their default bindings.
fn is_completion_command(function: *mut c_void) -> bool {
    let commands: [Command; 9] = [
        crate::completion::rl_complete,
        crate::completion::rl_possible_completions,
        crate::completion::rl_insert_completions,
        crate::completion::rl_menu_complete,
        crate::completion::rl_backward_menu_complete,
        crate::completion::rl_old_menu_complete,
        crate::completion::rl_export_completions,
        crate::completion::rl_vi_complete,
        crate::editing::rl_delete_or_show_completions,
    ];
    !function.is_null() && commands.iter().any(|command| address(*command) == function)
}

/// The engine event for a command whose state lives in the editor rather
/// than in the line: the numeric argument and the editing mode.
fn native_equivalent(entry: KeymapEntry, keys: &[u8]) -> Option<ReedlineEvent> {
    if entry.r#type != ISFUNC || entry.function.is_null() {
        return None;
    }
    let function = entry.function;
    if function == address(crate::editing::rl_universal_argument) {
        return Some(ReedlineEvent::UniversalArgument);
    }
    if function == address(crate::editing::rl_digit_argument) {
        // GNU reads the digit from the dispatching key, meta bit stripped.
        return match keys.last()? & 0x7f {
            digit @ b'0'..=b'9' => Some(ReedlineEvent::DigitArgument(Some(digit - b'0'))),
            b'-' => Some(ReedlineEvent::DigitArgument(None)),
            _ => None,
        };
    }
    if function == address(crate::editing::rl_emacs_editing_mode) {
        return Some(ReedlineEvent::SwitchMode(PromptEditMode::Emacs));
    }
    if function == address(crate::vi::rl_vi_editing_mode) {
        return Some(ReedlineEvent::SwitchMode(PromptEditMode::Vi(
            PromptViMode::Insert,
        )));
    }
    None
}

fn is_prefix_command(function: *mut c_void) -> bool {
    function == address(crate::editing::rl_digit_argument)
        || function == address(crate::editing::rl_universal_argument)
}

fn command_from_pointer(pointer: *mut c_void) -> state::RlCommandFunc {
    if pointer.is_null() {
        None
    } else {
        // SAFETY: `ISFUNC` keymap entries hold a `rl_command_func_t *`.
        Some(unsafe { std::mem::transmute::<*mut c_void, Command>(pointer) })
    }
}

/// GNU's dispatcher records the command a key ran in `rl_last_func`; the
/// keys the wrapped mode runs natively are recorded as their default
/// command, so `rl_complete`'s second-TAB listing and `rl_menu_complete`'s
/// cycling see the same history of commands as under GNU.
fn note_native_command(entry: KeymapEntry) {
    if entry.r#type == ISFUNC && !is_prefix_command(entry.function) {
        if let Some(function) = command_from_pointer(entry.function) {
            state::set_last_func(Some(function));
        }
    }
}

fn macro_text(entry: KeymapEntry) -> Vec<u8> {
    if entry.function.is_null() {
        Vec::new()
    } else {
        // SAFETY: `ISMACR` entries hold a NUL-terminated macro string owned
        // by the keymap.
        unsafe { CStr::from_ptr(entry.function as *const c_char) }
            .to_bytes()
            .to_vec()
    }
}

// --- Running a dispatched command ------------------------------------------

/// Runs the commands [`AbiEditMode`] routes through the ABI, synchronously,
/// against the live line.  Other payloads go to the fallback handler, if
/// any, or are declined (and suspend `read_line` as usual).
#[derive(Default)]
pub struct AbiCommandHandler {
    fallback: Option<Box<dyn HostCommandHandler>>,
}

impl AbiCommandHandler {
    /// A handler for the bridge's own commands only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pass payloads that are not the bridge's to `fallback` — the host's
    /// own synchronous commands, such as bash `bind -x`.
    #[must_use]
    pub fn with_fallback(mut self, fallback: Box<dyn HostCommandHandler>) -> Self {
        self.fallback = Some(fallback);
        self
    }
}

impl HostCommandHandler for AbiCommandHandler {
    fn try_edit(&mut self, invocation: &HostInvocation<'_>, line: &mut HostLine) -> Option<usize> {
        let target = DispatchTarget::decode(invocation.command)?;
        let KeyResolution::Binding { entry, .. } =
            keymap::resolve_key_sequence(target.keymap(), &target.keys)
        else {
            return None;
        };
        // Check the actual binding. A plugin on the same key could print
        // or accept the line and needs the normal host-command path.
        if entry.r#type != ISFUNC || !is_ring_command(entry.function) {
            return None;
        }
        let point = line.insertion_point;
        let len = line.buffer.len();
        let status = run_dispatch(&target, invocation, line);
        debug_assert_eq!(status, HostCommandStatus::Continue);
        // GNU rl_do_undo (undo.c, UNDO_DELETE) reinserts at the cut's
        // start, leaving point at its far end even for a forward kill.
        Some(if line.buffer.len() < len {
            line.insertion_point + (len - line.buffer.len())
        } else {
            point
        })
    }

    fn run(&mut self, invocation: &HostInvocation<'_>, line: &mut HostLine) -> HostCommandStatus {
        if is_dispatch_command(invocation.command) {
            return run_command(invocation, line);
        }
        match self.fallback.as_mut() {
            Some(fallback) => fallback.run(invocation, line),
            None => HostCommandStatus::Declined,
        }
    }
}

/// The line text the ABI last handed back to an editor.  A dispatch that
/// finds different text knows ruline edited the line in between, so GNU's
/// undo list no longer describes it.
static LAST_SYNCED_LINE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// `rl_executing_keyseq`'s storage while a live command runs.
static EXECUTING_KEYSEQ: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Run a dispatch command (an [`AbiEditMode`] payload) against `line`, the
/// way GNU's `_rl_dispatch_subseq` runs a bound function: the line is
/// mirrored into `rl_line_buffer`/`rl_point`/`rl_end`/`rl_mark`, the
/// numeric argument into `rl_numeric_arg`/`rl_explicit_arg`, the keys into
/// `rl_executing_keyseq`/`rl_executing_keymap`/`rl_executing_key`; the
/// function is called with `(count, key)`; then the edited line, `rl_done`,
/// `rl_eof_found`, a requested `rl_on_new_line` and any input the command
/// pushed back are handed back.
///
/// [`AbiCommandHandler`] calls this from inside `read_line`.  A host whose
/// `read_line` returned the payload suspended instead (a key pressed while a
/// non-incremental search string was being typed) runs it with
/// [`run_suspended_command`].  Payloads that are not dispatch commands, or
/// that name a keymap the bridge never dispatched from, are declined.
pub fn run_command(invocation: &HostInvocation<'_>, line: &mut HostLine) -> HostCommandStatus {
    let Some(target) = DispatchTarget::decode(invocation.command) else {
        return HostCommandStatus::Declined;
    };
    run_dispatch(&target, invocation, line)
}

fn run_dispatch(
    target: &DispatchTarget,
    invocation: &HostInvocation<'_>,
    line: &mut HostLine,
) -> HostCommandStatus {
    let _live = LiveScope::enter();
    // Requests left over from ABI calls outside any command do not belong
    // to this one.
    take_on_new_line();
    take_redisplay();

    let mark_given = sync_line_in(line);
    keymap::enter_dispatch_keymap(target.keymap());
    if let Some(previous) = &target.previous_native {
        crate::editing::break_kill_chain();
        state::set_last_func(None);
        if let KeyResolution::Binding { entry, .. } =
            keymap::resolve_key_sequence(target.keymap(), previous)
        {
            note_native_command(entry);
        }
    }
    let macro_keys = dispatch(target, invocation.count, invocation.explicit_count);
    sync_line_out(line, mark_given);

    line.on_new_line |= take_on_new_line();
    // The engine repaints after every command it runs.
    take_redisplay();
    line.replay.extend(macro_keys);
    line.replay.extend(take_pushed_input());

    finish_status()
}

/// Run a dispatch command against a suspended editor's line and write the
/// result back with `run_edit_commands`.  For hosts whose `read_line`
/// returned [`Signal::HostCommand`](ruline::Signal::HostCommand) with a
/// payload [`is_dispatch_command`] accepts.  Keys the command pushed back are
/// not replayed on this path.
pub fn run_suspended_command(editor: &mut Reedline, command: &str) -> HostCommandStatus {
    let before = HostLine {
        buffer: editor.current_buffer_contents().to_string(),
        insertion_point: editor.current_insertion_point(),
        ..HostLine::default()
    };
    let mut line = before.clone();
    let invocation = HostInvocation {
        command,
        count: 1,
        explicit_count: false,
    };
    let status = run_command(&invocation, &mut line);
    if status != HostCommandStatus::Declined
        && (line.buffer != before.buffer || line.insertion_point != before.insertion_point)
    {
        replace_editor_line(editor, &line);
    }
    status
}

/// Look `target` up and run what it is bound to.  Returns the keys of a
/// macro binding, which the engine replays.
fn dispatch(target: &DispatchTarget, count: i32, explicit_count: bool) -> Vec<KeyCombination> {
    let key = target.keys.last().map_or(0, |key| c_int::from(*key));
    match keymap::resolve_key_sequence(target.keymap(), &target.keys) {
        KeyResolution::Binding { map, entry } if entry.r#type == ISFUNC => {
            match command_from_pointer(entry.function) {
                Some(function) => {
                    call_bound_function(function, map, key, &target.keys, count, explicit_count);
                }
                // GNU rings the bell for a key bound to nothing.
                None => ring_bell(),
            }
            Vec::new()
        }
        KeyResolution::Binding { entry, .. } if entry.r#type == ISMACR => {
            bytes_to_keys(&macro_text(entry))
        }
        _ => {
            ring_bell();
            Vec::new()
        }
    }
}

fn ring_bell() {
    // SAFETY: writes one bell character.
    unsafe { crate::line::rl_ding() };
}

/// `_rl_dispatch_subseq`'s bookkeeping around one bound function.
fn call_bound_function(
    function: Command,
    map: Keymap,
    key: c_int,
    keys: &[u8],
    count: i32,
    explicit_count: bool,
) {
    state::set_numeric_arg(count.saturating_abs());
    state::set_argument_sign(if count < 0 { -1 } else { 1 });
    state::set_explicit_arg(c_int::from(explicit_count));
    set_executing_keyseq(keys);
    keymap::set_executing_key(map, key);

    state::set_dispatching(1);
    terminal::add_state(terminal::RL_STATE_DISPATCHING);
    // A plugin can call rl_kill_text directly, or do nothing to the
    // ring. Apply GNU's generation check even outside command wrappers.
    let generation = crate::editing::begin_command();
    {
        // GNU leaves output processing on while a bound function runs; the
        // editor's raw mode turned it off.
        let _output = OutputProcessing::enable();
        // SAFETY: an `ISFUNC` binding is a `rl_command_func_t`; GNU passes
        // the signed argument and the dispatching key.
        unsafe { function(count, key) };
        flush_output();
    }
    terminal::remove_state(terminal::RL_STATE_DISPATCHING);
    state::set_dispatching(0);

    // GNU keeps `rl_last_func` for a prefix command, or when the command
    // left input pending for the next one.
    if state::pending_input() == 0 && !is_prefix_command(address(function)) {
        crate::editing::end_command(generation, false);
        state::set_last_func(Some(function));
    }
    state::reset_argument();
}

fn set_executing_keyseq(keys: &[u8]) {
    let mut storage = lock(&EXECUTING_KEYSEQ);
    storage.clear();
    storage.extend_from_slice(keys);
    storage.push(0);
    // SAFETY: the buffer lives in a static and is only replaced by the next
    // dispatch, as GNU's `rl_executing_keyseq` is.
    unsafe {
        ptr::addr_of_mut!(state::rl_executing_keyseq).write(storage.as_mut_ptr() as *mut c_char)
    };
    state::set_key_sequence_length(keys.len() as c_int);
}

fn finish_status() -> HostCommandStatus {
    if state::done() == 0 {
        return HostCommandStatus::Continue;
    }
    if state::eof_found() != 0 || terminal::state_is_set(terminal::RL_STATE_EOF) {
        HostCommandStatus::EndOfFile
    } else {
        HostCommandStatus::Accept
    }
}

/// Input a command pushed back for the next key reads (`rl_execute_next`,
/// `rl_stuff_char`, `rl_push_macro_input`), in GNU's read order.
fn take_pushed_input() -> Vec<KeyCombination> {
    let mut bytes = Vec::new();
    while bytes.len() < MAX_PUSHED_INPUT {
        let key = crate::macros::read_key();
        if key < 0 {
            break;
        }
        bytes.push(key as u8);
    }
    bytes_to_keys(&bytes)
}

fn flush_output() {
    // SAFETY: flushes every C output stream, as GNU's redisplay flushes
    // `rl_outstream` before the screen is touched again.
    unsafe { libc::fflush(ptr::null_mut()) };
}

/// Turns the terminal's output processing (`OPOST`/`ONLCR`) on while a bound
/// function runs and restores the editor's raw mode afterwards: GNU's
/// `rltty.c` never touches output flags, so a plugin's `printf("...\n")`
/// ends its line the way it does under GNU.
#[cfg(unix)]
struct OutputProcessing(Option<libc::termios>);

#[cfg(unix)]
impl OutputProcessing {
    fn enable() -> Self {
        let fd = libc::STDOUT_FILENO;
        // SAFETY: `termios` is plain data filled by `tcgetattr`.
        unsafe {
            if libc::isatty(fd) == 0 {
                return OutputProcessing(None);
            }
            let mut settings: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut settings) != 0 || settings.c_oflag & libc::OPOST != 0 {
                return OutputProcessing(None);
            }
            let saved = settings;
            settings.c_oflag |= libc::OPOST | libc::ONLCR;
            if libc::tcsetattr(fd, libc::TCSANOW, &settings) != 0 {
                return OutputProcessing(None);
            }
            OutputProcessing(Some(saved))
        }
    }
}

#[cfg(unix)]
impl Drop for OutputProcessing {
    fn drop(&mut self) {
        if let Some(saved) = self.0.take() {
            // SAFETY: restores the settings read in `enable`.
            unsafe { libc::tcsetattr(libc::STDOUT_FILENO, libc::TCSANOW, &saved) };
        }
    }
}

/// Windows consoles keep output processing in the editor's raw mode.
#[cfg(not(unix))]
struct OutputProcessing;

#[cfg(not(unix))]
impl OutputProcessing {
    fn enable() -> Self {
        OutputProcessing
    }
}

/// Mirror the editor line into the ABI globals.  Returns the value written
/// to `rl_mark`, so a change can be told from the stand-in for "no mark".
fn sync_line_in(line: &HostLine) -> c_int {
    let bytes = line.buffer.as_bytes();
    if lock(&LAST_SYNCED_LINE).as_slice() != bytes {
        // SAFETY: drops the ABI undo list, which described another text.
        unsafe { crate::undo::rl_free_undo_list() };
    }
    state::set_line_bytes(bytes);
    let end = state::end();
    let clamp = |offset: usize| c_int::try_from(offset).unwrap_or(c_int::MAX).min(end);
    state::set_point(clamp(line.insertion_point));
    let mark = line.mark.map_or(0, clamp);
    state::set_mark(mark);
    state::set_done(0);
    state::set_eof_found(0);
    terminal::remove_state(terminal::RL_STATE_DONE | terminal::RL_STATE_EOF);
    mark
}

/// Read the ABI line back into `line`.  `rl_line_buffer` is bytes; text that
/// is not UTF-8 is converted lossily with the offsets mapped across.
fn sync_line_out(line: &mut HostLine, mark_given: c_int) {
    let bytes = crate::editing::line_slice().to_vec();
    let end = bytes.len();
    let offset = |value: c_int| usize::try_from(value).unwrap_or(0).min(end);
    let point = offset(state::point());
    let mark_value = state::mark();
    let mark = offset(mark_value);
    match String::from_utf8(bytes) {
        Ok(text) => {
            line.buffer = text;
            line.insertion_point = point;
            if line.mark.is_some() || mark_value != mark_given {
                line.mark = Some(mark);
            }
        }
        Err(error) => {
            let bytes = error.into_bytes();
            let lossy = |index: usize| String::from_utf8_lossy(&bytes[..index]).len();
            line.insertion_point = lossy(point);
            if line.mark.is_some() || mark_value != mark_given {
                line.mark = Some(lossy(mark));
            }
            line.buffer = String::from_utf8_lossy(&bytes).into_owned();
        }
    }
    let mut synced = lock(&LAST_SYNCED_LINE);
    synced.clear();
    synced.extend_from_slice(line.buffer.as_bytes());
}

/// Replace the editor line with `line` through the public edit commands.
fn replace_editor_line(editor: &mut Reedline, line: &HostLine) {
    let mut position = line.insertion_point.min(line.buffer.len());
    while !line.buffer.is_char_boundary(position) {
        position -= 1;
    }
    editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(line.buffer.clone()),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

// --- Line start, history and the event hook ---------------------------------

/// Run `rl_startup_hook` and `rl_pre_input_hook` for a new line of `editor`,
/// with `rl_line_buffer` mirroring the editor line, and seed the editor with
/// the text and point the hooks left — GNU's
/// `rl_pre_input_hook = prefill` idiom.  Call before `read_line`.
pub fn run_line_start_hooks(editor: &mut Reedline) {
    let _live = LiveScope::enter();
    let before = HostLine {
        buffer: editor.current_buffer_contents().to_string(),
        insertion_point: editor.current_insertion_point(),
        ..HostLine::default()
    };
    let mark_given = sync_line_in(&before);
    crate::completion::run_startup_hook();
    crate::completion::run_pre_input_hook();
    flush_output();
    seed_editor(editor, &before, mark_given);
}

/// Copy the ABI line into a fresh `editor` when hooks that already ran left
/// text in it (`readline()` runs its hooks itself, in GNU's order).
pub(crate) fn seed_editor_from_abi(editor: &mut Reedline) {
    seed_editor(editor, &HostLine::default(), 0);
}

fn seed_editor(editor: &mut Reedline, before: &HostLine, mark_given: c_int) {
    let mut after = before.clone();
    sync_line_out(&mut after, mark_given);
    take_on_new_line();
    take_redisplay();
    if after.buffer != before.buffer || after.insertion_point != before.insertion_point {
        replace_editor_line(editor, &after);
    }
}

/// The lines in the ABI history list, oldest first.
fn abi_history_lines() -> Vec<String> {
    // SAFETY: `history_list` returns a NULL-terminated array of live entries
    // (or NULL when the list is empty).
    let list = unsafe { crate::history::history_list() };
    let mut lines = Vec::new();
    if list.is_null() {
        return lines;
    }
    let mut index = 0;
    loop {
        // SAFETY: walks the array up to its NULL terminator.
        let entry = unsafe { *list.add(index) };
        if entry.is_null() {
            break;
        }
        // SAFETY: a history entry's line is a NUL-terminated string.
        let text = unsafe { (*entry).line };
        if !text.is_null() {
            lines.push(
                unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        index += 1;
    }
    lines
}

/// A ruline history holding the entries the application added with
/// `add_history` (and friends), oldest first, so `Up`/`Down` and the history
/// searches recall them.  It is a snapshot: as under GNU, accepting a line
/// does not add it to the ABI list — the application calls `add_history`.
/// Empty entries are skipped, as ruline's history never stores one.
pub fn history_snapshot() -> Box<dyn History> {
    let lines = abi_history_lines();
    let mut history = FileBackedHistory::new(HISTORY_SIZE.max(lines.len() + 1)).unwrap_or_default();
    for line in lines {
        let _ = history.save(HistoryItem::from_command_line(line));
    }
    Box::new(history)
}

fn event_hook() -> crate::completion::RlHookFunc {
    // SAFETY: plain read of a function-pointer global.
    unsafe { ptr::addr_of!(crate::completion::rl_event_hook).read() }
}

/// Run `rl_event_hook` once.  Returns whether the hook asked for a redisplay
/// (`rl_redisplay`, `rl_forced_update_display`, `rl_on_new_line`).
fn run_event_hook() -> bool {
    let Some(hook) = event_hook() else {
        return false;
    };
    let _live = LiveScope::enter();
    // SAFETY: the application owns the hook and promised this ABI.
    unsafe { hook() };
    flush_output();
    take_redisplay() | take_on_new_line()
}

/// Record the editing mode `editor` ended in, so the next `readline()`
/// starts in it as GNU's does: a switch made natively (a rebound
/// `vi-editing-mode` key runs as the engine's own mode switch) never went
/// through the ABI state.  The keymap selection is left alone unless the
/// mode changed, keeping an application keymap chosen with `rl_set_keymap`.
pub(crate) fn remember_editing_mode(editor: &Reedline) {
    let vi = match editor.prompt_edit_mode() {
        PromptEditMode::Vi(_) => true,
        PromptEditMode::Default | PromptEditMode::Emacs => false,
        _ => return,
    };
    if vi != keymap::vi_mode() {
        if vi {
            keymap::enter_dispatch_keymap(keymap::vi_dispatch_keymap(false));
        } else {
            keymap::set_emacs_mode();
        }
    }
}

/// The editor `readline()` reads with: GNU's emacs or vi mode (per
/// `rl_editing_mode`, the other registered for the mode-switch commands),
/// both routed through the ABI keymaps with GNU completion, dispatched
/// commands run synchronously, `add_history` entries recalled, and
/// `rl_event_hook` polled while waiting for input at
/// `rl_set_keyboard_input_timeout`'s interval — a hook that sets `rl_done`
/// accepts the line.
pub(crate) fn abi_editor() -> Reedline {
    crate::editing::break_kill_chain();
    let emacs: Box<dyn EditMode> = Box::new(AbiEditMode::blocking_emacs());
    let vi: Box<dyn EditMode> =
        Box::new(AbiEditMode::new(Box::<Vi>::default()).with_completion(CompletionRouting::Abi));
    let (active, standby) = if keymap::vi_mode() {
        (vi, emacs)
    } else {
        (emacs, vi)
    };
    let mut editor = Reedline::create()
        .with_edit_mode(active)
        .with_additional_edit_mode(standby)
        .with_host_command_handler(Box::new(AbiCommandHandler::new()))
        .with_history(history_snapshot());

    if event_hook().is_some() {
        let repaint = editor.repaint_signal();
        let accept = Arc::new(AtomicBool::new(false));
        let interval = u64::try_from(state::keyboard_timeout())
            .unwrap_or(0)
            .max(1_000);
        let flag = Arc::clone(&accept);
        editor = editor
            .with_break_signal(accept)
            .with_poll_interval(Duration::from_micros(interval))
            .with_idle_callback(Box::new(move || {
                if run_event_hook() {
                    repaint.request_repaint();
                }
                if state::done() != 0 {
                    flag.store(true, Ordering::SeqCst);
                }
            }));
    }
    editor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(code: KeyCode, modifiers: KeyModifiers) -> Vec<u8> {
        key_bytes(code, modifiers).expect("a terminal key")
    }

    #[test]
    fn keys_encode_as_the_bytes_gnu_keymaps_index() {
        let none = KeyModifiers::NONE;
        let control = KeyModifiers::CONTROL;
        let alt = KeyModifiers::ALT;
        assert_eq!(bytes(KeyCode::Char('a'), none), b"a");
        assert_eq!(bytes(KeyCode::Char('A'), KeyModifiers::SHIFT), b"A");
        assert_eq!(bytes(KeyCode::Char('é'), none), "é".as_bytes());
        assert_eq!(bytes(KeyCode::Char('a'), control), [0x01]);
        assert_eq!(bytes(KeyCode::Char('x'), control), [0x18]);
        assert_eq!(bytes(KeyCode::Char(' '), control), [0x00]);
        assert_eq!(bytes(KeyCode::Char('7'), control), [0x1f]);
        assert_eq!(bytes(KeyCode::Char('_'), control), [0x1f]);
        assert_eq!(bytes(KeyCode::Char('f'), alt), b"\x1bf");
        assert_eq!(bytes(KeyCode::Char('h'), control | alt), [ESC, 0x08]);
        assert_eq!(bytes(KeyCode::Enter, none), b"\r");
        assert_eq!(bytes(KeyCode::Tab, none), b"\t");
        assert_eq!(bytes(KeyCode::Backspace, none), [0x7f]);
        assert_eq!(bytes(KeyCode::Esc, none), [ESC]);
        assert_eq!(bytes(KeyCode::Up, none), b"\x1b[A");
        assert_eq!(bytes(KeyCode::Right, control), b"\x1b[1;5C");
        assert_eq!(bytes(KeyCode::Delete, none), b"\x1b[3~");
        assert_eq!(bytes(KeyCode::Delete, control), b"\x1b[3;5~");
        assert_eq!(bytes(KeyCode::Home, none), b"\x1b[H");
        assert_eq!(bytes(KeyCode::F(1), none), b"\x1bOP");
        assert_eq!(bytes(KeyCode::F(5), none), b"\x1b[15~");
        assert_eq!(key_bytes(KeyCode::Char('1'), control), None);
        assert_eq!(key_bytes(KeyCode::CapsLock, none), None);
    }

    #[test]
    fn byte_streams_decode_back_into_keys() {
        let keys: Vec<(KeyModifiers, KeyCode)> = [
            (KeyModifiers::NONE, KeyCode::Char('l')),
            (KeyModifiers::NONE, KeyCode::Char('é')),
            (KeyModifiers::CONTROL, KeyCode::Char('a')),
            (KeyModifiers::ALT, KeyCode::Char('f')),
            (KeyModifiers::NONE, KeyCode::Enter),
            (KeyModifiers::NONE, KeyCode::Tab),
            (KeyModifiers::NONE, KeyCode::Backspace),
            (KeyModifiers::NONE, KeyCode::Up),
            (KeyModifiers::CONTROL, KeyCode::Right),
            (KeyModifiers::NONE, KeyCode::Delete),
            (KeyModifiers::NONE, KeyCode::F(2)),
            (KeyModifiers::NONE, KeyCode::F(12)),
        ]
        .into_iter()
        .collect();
        let stream: Vec<u8> = keys
            .iter()
            .flat_map(|(modifiers, code)| bytes(*code, *modifiers))
            .collect();
        let decoded: Vec<(KeyModifiers, KeyCode)> = bytes_to_keys(&stream)
            .into_iter()
            .map(|key| (key.modifier, key.key_code))
            .collect();
        assert_eq!(decoded, keys);

        // A lone trailing ESC is the Escape key; a byte that is not UTF-8 is
        // read as its Latin-1 character.
        let tail = bytes_to_keys(b"\xff\x1b");
        assert_eq!(tail[0].key_code, KeyCode::Char('\u{ff}'));
        assert_eq!(tail[1].key_code, KeyCode::Esc);
    }

    #[test]
    fn dispatch_payloads_round_trip_only_for_registered_keymaps() {
        let map = 0x1234_usize as Keymap;
        let payload = DispatchTarget {
            map: map as usize,
            keys: vec![0x18, 0x15],
            previous_native: Some(vec![0x00]),
        }
        .encode();
        assert!(is_dispatch_command(&payload));
        assert!(DispatchTarget::decode(&payload).is_none(), "unregistered");

        register_dispatch_keymap(map);
        let target = DispatchTarget::decode(&payload).expect("registered keymap");
        assert_eq!(target.map, 0x1234);
        assert_eq!(target.keys, vec![0x18, 0x15]);
        assert_eq!(target.previous_native, Some(vec![0x00]));
        assert!(DispatchTarget::decode("readline-abi/dispatch:1234:1").is_none());
        assert!(DispatchTarget::decode("readline-abi/dispatch:1234:").is_none());
        assert!(!is_dispatch_command("bind -x payload"));
    }
}
