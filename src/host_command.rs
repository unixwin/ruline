//! Synchronous host commands: a key binding whose body the host runs
//! against the live line inside [`Reedline::read_line`].
//!
//! GNU readline dispatches every key to a `rl_command_func_t` that reads and
//! edits `rl_line_buffer`/`rl_point`/`rl_mark`, may set `rl_done`, and returns
//! to the input loop, which then redisplays (readline.c
//! `_rl_dispatch_subseq`). Bash's `bind -x` follows the same shape with
//! `READLINE_LINE`/`READLINE_POINT`/`READLINE_MARK`. A
//! [`ReedlineEvent::ExecuteHostCommand`] on its own *suspends* the editor
//! instead: `read_line` returns [`Signal::HostCommand`] and the host resumes
//! it with another call. That is the right shape for running a shell command
//! with the terminal handed back, but not for a bindable function that edits
//! the line in place and keeps the prompt live.
//!
//! A [`HostCommandHandler`] installed with
//! [`Reedline::with_host_command_handler`] closes that gap: the engine hands
//! it the payload of each `ExecuteHostCommand` together with the line, the
//! handler edits the line in place, and its [`HostCommandStatus`] tells the
//! engine to keep editing, accept the line, or end input. A handler that
//! [`declines`](HostCommandStatus::Declined) a payload leaves the old
//! suspending behaviour in place, so hosts can mix both kinds of command.
//!
//! [`Reedline::read_line`]: crate::Reedline::read_line
//! [`Reedline::with_host_command_handler`]: crate::Reedline::with_host_command_handler
//! [`ReedlineEvent::ExecuteHostCommand`]: crate::ReedlineEvent::ExecuteHostCommand
//! [`Signal::HostCommand`]: crate::Signal::HostCommand

use crate::KeyCombination;

/// Runs [`ExecuteHostCommand`](crate::ReedlineEvent::ExecuteHostCommand)
/// payloads synchronously against the live line.
///
/// The engine calls [`run`](Self::run) from inside `read_line`, while the
/// terminal is still in the editor's raw mode — the same state GNU readline
/// leaves the terminal in while a bound function runs. After the call the
/// engine applies the edited [`HostLine`] as one undoable change and
/// repaints.
pub trait HostCommandHandler: Send {
    /// Optionally handle a line edit that can neither move the terminal
    /// cursor nor end the read. This skips the terminal position query
    /// made before a command that might print. Return the byte offset
    /// in the original text where undo should leave the caret.
    ///
    /// Return `None` without changing anything to use [`run`](Self::run).
    fn try_edit(
        &mut self,
        _invocation: &HostInvocation<'_>,
        _line: &mut HostLine,
    ) -> Option<usize> {
        None
    }

    /// Run `invocation` against `line`, editing it in place.
    ///
    /// Return [`HostCommandStatus::Declined`] for a payload this handler
    /// does not own: the engine then suspends `read_line` with
    /// [`Signal::HostCommand`](crate::Signal::HostCommand) exactly as it does
    /// without a handler, and ignores any change made to `line`.
    fn run(&mut self, invocation: &HostInvocation<'_>, line: &mut HostLine) -> HostCommandStatus;
}

/// What invoked a host command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostInvocation<'a> {
    /// The [`ExecuteHostCommand`](crate::ReedlineEvent::ExecuteHostCommand)
    /// payload.
    pub command: &'a str,
    /// The numeric argument the command was dispatched under — GNU's
    /// `rl_numeric_arg * rl_arg_sign`, the `count` a bound function receives.
    /// `1` when no argument was typed.
    pub count: i32,
    /// Whether a numeric argument was typed (GNU `rl_explicit_arg`).
    pub explicit_count: bool,
}

/// The line state a [`HostCommandHandler`] reads and edits, plus the two
/// requests a bound function can make of the input loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostLine {
    /// The line text (GNU `rl_line_buffer`).
    pub buffer: String,
    /// Byte offset of the insertion point (GNU `rl_point`). The engine
    /// clamps it to the buffer and to a character boundary.
    pub insertion_point: usize,
    /// The saved mark (GNU `rl_mark`); `None` while no mark is set.
    pub mark: Option<usize>,
    /// Set by a command that wrote to the terminal below the prompt and left
    /// the cursor on a fresh line (GNU `rl_on_new_line`, which
    /// `rl_forced_update_display` and the completion listings call): the
    /// prompt is redrawn under that output instead of over it. A command that
    /// left the cursor inside the prompt's rows keeps the prompt where it is.
    pub on_new_line: bool,
    /// Keys to read before the next terminal input, dispatched through the
    /// keymap like typed keys (GNU `rl_execute_next`, `rl_stuff_char`).
    pub replay: Vec<KeyCombination>,
}

/// How a host command finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostCommandStatus {
    /// Not this handler's payload: `read_line` suspends with
    /// [`Signal::HostCommand`](crate::Signal::HostCommand), as it does when no
    /// handler is installed. A key pressed during an incremental history
    /// search has already ended the search, keeping the found line, as GNU's
    /// dispatch of a bound key does.
    Declined,
    /// The command ran; editing continues with the line as the handler left
    /// it.
    Continue,
    /// The command accepted the line (GNU `rl_done`): `read_line` returns it
    /// as [`Signal::Success`](crate::Signal::Success), the same exit `Enter`
    /// takes.
    Accept,
    /// The command signalled end of input (GNU `rl_eof_found`): `read_line`
    /// returns [`Signal::CtrlD`](crate::Signal::CtrlD).
    EndOfFile,
}

/// `index` clamped into `text` and moved back onto a character boundary —
/// a bound function sets `rl_point`/`rl_mark` as raw byte offsets.
pub(crate) fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
