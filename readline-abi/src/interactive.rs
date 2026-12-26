//! `readline()`: GNU's blocking entry point, read with a ruline editor.
//!
//! The editor comes from [`crate::live`]: GNU's emacs or vi mode routed
//! through the ABI keymaps, so keys the application bound with
//! `rl_bind_key`/`rl_bind_keyseq`/`rl_generic_bind` run its functions against
//! the live line, completion runs through `rl_attempted_completion_function`
//! and the rest of GNU's completion state, `add_history` entries are recalled
//! with `Up`/`Down`, and `rl_event_hook` is polled while the editor waits.

use std::borrow::Cow;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::ptr;

use ruline::{HostCommandStatus, Prompt, PromptEditMode, PromptHistorySearch, Signal};

use crate::completion;
use crate::line;
use crate::live;
use crate::state;
use crate::terminal;

/// The prompt as GNU displays it: `rl_display_prompt` (which `rl_message`
/// and `rl_set_prompt` replace) with the `RL_PROMPT_START_IGNORE`/
/// `RL_PROMPT_END_IGNORE` markers removed, read at every repaint so a bound
/// function that changes it is shown.
struct AbiPrompt;

impl Prompt for AbiPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Owned(prompt_text())
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, _prompt_mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_history_search_indicator(
        &self,
        _history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
}

fn prompt_text() -> String {
    // GNU skips prompt output when the application has already painted it;
    // Reedline paints the prompt it is given, so hand it an empty prompt.
    if crate::display::already_prompted() != 0 {
        return String::new();
    }

    let prompt = match state::display_prompt() {
        prompt if !prompt.is_null() => prompt,
        _ => state::prompt(),
    };
    if prompt.is_null() {
        return String::new();
    }
    // SAFETY: the display prompt is a NUL-terminated string owned by this
    // library or by the application's `rl_message` buffer.
    let bytes: Vec<u8> = unsafe { CStr::from_ptr(prompt) }
        .to_bytes()
        .iter()
        .copied()
        .filter(|byte| *byte != 0x01 && *byte != 0x02)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn into_c_string(value: String) -> *mut c_char {
    match CString::new(value) {
        Ok(value) => unsafe { crate::misc_text::strdup(value.as_ptr()) },
        Err(_) => ptr::null_mut(),
    }
}

fn mark_done() {
    state::set_done(1);
    let current = state::readline_state();
    state::set_readline_state(current | line::RL_STATE_DONE);
}

fn mark_eof() {
    state::set_done(1);
    state::set_eof_found(1);
    let current = state::readline_state();
    state::set_readline_state(current | line::RL_STATE_DONE | line::RL_STATE_EOF);
}

/// How one `readline()` call ended.
enum Outcome {
    Line(String),
    /// Ctrl-C, or an aborted read: no line, not end of input.
    Aborted,
    Eof,
    Error,
}

/// Read plain text without putting a pipe or file into terminal mode.
/// Keep stdio buffering on the caller's FILE, including across stream switches.
#[cfg(unix)]
unsafe fn read_redirected() -> *mut c_char {
    crate::display::write_output(prompt_text().as_bytes());
    completion::run_pre_input_hook();
    let stream = state::effective_instream();
    let mut bytes = Vec::new();
    let limit = (i32::MAX - state::end().max(0)).saturating_sub(1) as usize;
    loop {
        // SAFETY: the application keeps its input FILE live during readline.
        let ch = unsafe { libc::fgetc(stream) };
        if ch == libc::EOF {
            if unsafe { libc::ferror(stream) } != 0 {
                return ptr::null_mut();
            }
            if bytes.is_empty() && state::end() == 0 {
                mark_eof();
                return ptr::null_mut();
            }
            break;
        }
        if ch == i32::from(b'\n') {
            break;
        }
        if bytes.len() >= limit {
            return ptr::null_mut();
        }
        bytes.push(ch as u8);
    }

    // Preserve any text and insertion point supplied by startup hooks.
    let Ok(text) = CString::new(bytes) else {
        return ptr::null_mut();
    };
    if state::end() == 0 {
        line::set_line_bytes(text.as_bytes());
    } else {
        unsafe { line::rl_insert_text(text.as_ptr()) };
    }
    mark_done();
    // SAFETY: rl_initialize created the NUL-terminated ABI line buffer.
    unsafe { crate::misc_text::strdup(state::line_buffer()) }
}

/// Read one line with ruline and return a malloc-compatible C string.
///
/// A NULL return means EOF, an interrupt, or a terminal error, matching the
/// readline contract.  The final buffer is mirrored into the exported state
/// globals before returning.
#[no_mangle]
pub unsafe extern "C" fn readline(prompt: *const c_char) -> *mut c_char {
    line::set_prompt(prompt);
    line::rl_initialize();

    // Everything below runs ABI code (hooks, bound functions) for the ruline
    // editor, which owns the screen until the line is read.
    let _live = live::LiveScope::enter();

    // GNU calls the startup hook before the first prompt and the pre-input
    // hook once the prompt is on screen.  Both run before any input is read.
    completion::run_startup_hook();

    if state::pending_input() == libc::EOF {
        state::set_pending_input(0);
        mark_eof();
        return ptr::null_mut();
    }

    #[cfg(unix)]
    {
        let stream = state::effective_instream();
        // SAFETY: the caller supplies a live FILE or defaults to stdin.
        if !stream.is_null() && unsafe { libc::isatty(libc::fileno(stream)) } == 0 {
            return unsafe { read_redirected() };
        }
    }

    let mut editor = live::abi_editor();

    // GNU readline puts the terminal in editing mode and installs its signal
    // handlers around readline_internal(); both are restored before returning.
    terminal::prep_for_input();
    // SAFETY: signal dispositions are restored below.
    unsafe { terminal::rl_set_signals() };

    completion::run_pre_input_hook();
    // Text the hooks inserted (`rl_insert_text` from a pre-input hook) is the
    // line the user starts editing.
    live::seed_editor_from_abi(&mut editor);

    let outcome = loop {
        match editor.read_line(&AbiPrompt) {
            // An `rl_event_hook` that set `rl_done` breaks the read: GNU
            // returns the line as it stands.
            Ok(Signal::Success(buffer)) | Ok(Signal::ExternalBreak(buffer)) => {
                break Outcome::Line(buffer)
            }
            Ok(Signal::HostCommand(command)) => {
                // A bound key pressed while a search string was being typed
                // suspends the editor instead of running in place: run it
                // against the suspended line and resume.
                match live::run_suspended_command(&mut editor, &command) {
                    HostCommandStatus::Accept => {
                        // The suspended editor never ended the line on screen.
                        crate::display::write_output(b"\r\n");
                        break Outcome::Line(editor.current_buffer_contents().to_string());
                    }
                    HostCommandStatus::EndOfFile => break Outcome::Eof,
                    _ => continue,
                }
            }
            Ok(Signal::CtrlC) => break Outcome::Aborted,
            Ok(Signal::CtrlD) => break Outcome::Eof,
            // `Signal` is non-exhaustive; treat an unknown future signal like
            // an aborted read rather than pretending a line was accepted.
            Ok(_) => break Outcome::Aborted,
            Err(_) => break Outcome::Error,
        }
    };
    live::remember_editing_mode(&editor);

    let result = match outcome {
        Outcome::Line(buffer) => {
            line::set_line_bytes(buffer.as_bytes());
            mark_done();
            into_c_string(buffer)
        }
        Outcome::Aborted => {
            line::set_line_bytes(b"");
            mark_done();
            ptr::null_mut()
        }
        Outcome::Eof => {
            line::set_line_bytes(b"");
            mark_eof();
            ptr::null_mut()
        }
        Outcome::Error => ptr::null_mut(),
    };

    terminal::deprep_for_input();
    // SAFETY: restores the application's signal dispositions.
    unsafe { terminal::rl_clear_signals() };

    result
}
