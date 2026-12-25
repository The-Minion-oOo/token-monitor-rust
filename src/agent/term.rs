//! The terminal itself: the keys it sends, its size, and how it gets back to normal.

use std::io::{self, IsTerminal, Write};
use std::sync::{Mutex, Once};
use unicode_general_category::{GeneralCategory, get_general_category};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Tab,
    Enter,
    Backspace,
    /// Ctrl+C, which is a key like any other while the terminal is raw.
    Interrupt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Input {
    Key(Key),
    #[cfg_attr(unix, allow(dead_code))]
    Resized,
}

/// Turns what a terminal sends into keys. An arrow arrives as several characters.
#[derive(Clone, Copy, Default)]
enum Keys {
    #[default]
    Plain,
    Escape,
    Sequence,
}

impl Keys {
    fn read(&mut self, sent: char) -> Option<Key> {
        let state = std::mem::take(self);
        match (state, sent) {
            (_, '\x1b') => *self = Self::Escape,
            (Self::Escape, '[' | 'O') => *self = Self::Sequence,
            // Alt and a key.
            (Self::Escape, _) => (),
            (Self::Sequence, ' '..='?') => *self = Self::Sequence,
            (Self::Sequence, 'A') => return Some(Key::Up),
            (Self::Sequence, 'B') => return Some(Key::Down),
            (Self::Sequence, 'C') => return Some(Key::Right),
            (Self::Sequence, 'D') => return Some(Key::Left),
            (Self::Sequence, _) => (),
            (Self::Plain, '\x03') => return Some(Key::Interrupt),
            (Self::Plain, '\t') => return Some(Key::Tab),
            (Self::Plain, '\r' | '\n') => return Some(Key::Enter),
            (Self::Plain, '\x08' | '\x7f') => return Some(Key::Backspace),
            (Self::Plain, sent) if sent.is_control() => (),
            (Self::Plain, sent) => return Some(Key::Char(sent)),
        }
        None
    }

    /// Nothing follows for now, so an Escape was the key itself.
    fn pause(&mut self) {
        if matches!(self, Self::Escape) {
            *self = Self::Plain;
        }
    }
}

/// Whether a person can answer here. Anything else gets plain lines.
pub(super) fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var_os("CI").is_none_or(|ci| ci.is_empty())
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
        && system::modes().is_ok()
}

/// What to undo. It is kept here so that a panic on any thread can do it too.
static OPEN: Mutex<Option<(system::Modes, bool)>> = Mutex::new(None);

// Lines never wrap, and nothing is left in the scrollback.
const ENTER: &str = "\x1b[?1049h\x1b[?7l\x1b[?25l\x1b[2J";
const LEAVE: &str = "\x1b[0m\x1b[?2026l\x1b[?7h\x1b[?25h\x1b[?1049l";

/// Sends each key at once and shows none of them until this is dropped.
pub(super) struct Raw;

impl Raw {
    /// Only for the keys, as for a secret.
    pub(super) fn keys() -> io::Result<Self> {
        Self::enter(false)
    }

    /// The whole terminal, with what was in it before kept aside.
    pub(super) fn screen() -> io::Result<Self> {
        let raw = Self::enter(true)?;
        print(ENTER)?;
        Ok(raw)
    }

    fn enter(screen: bool) -> io::Result<Self> {
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            let report = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic| {
                // Otherwise the message would vanish with the screen.
                leave();
                report(panic);
            }));
        });
        let modes = system::modes()?;
        *OPEN.lock().unwrap_or_else(|poison| poison.into_inner()) = Some((modes, screen));
        let raw = Self;
        system::raw(screen)?;
        Ok(raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        leave();
    }
}

/// Whether the screen is still ours. A crash of a background task gives it back, and the rest of
/// the program goes on.
pub(super) fn open() -> bool {
    OPEN.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .is_some()
}

fn leave() {
    let open = OPEN
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    if let Some((modes, screen)) = open {
        if screen {
            let _ = print(LEAVE);
        }
        system::restore(&modes);
    }
}

/// Names from logs and other devices can hold anything. What controls a terminal, reorders its
/// text or picks another form of a character is left out.
pub(super) fn printable(text: &str) -> String {
    text.chars()
        .filter(|&letter| {
            letter == ' '
                || letter.is_ascii_graphic()
                || !letter.is_ascii()
                    && !matches!(letter, '\u{fe00}'..='\u{fe0f}')
                    && !matches!(
                        get_general_category(letter),
                        GeneralCategory::Control
                            | GeneralCategory::Format
                            | GeneralCategory::LineSeparator
                            | GeneralCategory::ParagraphSeparator
                    )
        })
        .collect()
}

pub(super) fn print(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

/// Columns and rows.
pub(super) fn size() -> (usize, usize) {
    system::size()
        .map(|(columns, rows)| (usize::from(columns), usize::from(rows)))
        .filter(|(columns, rows)| *columns > 0 && *rows > 0)
        .unwrap_or((80, 24))
}

/// Waits for keys until `take` returns false or the terminal is gone.
pub(super) fn read(take: impl FnMut(Input) -> bool) -> io::Result<()> {
    system::read(take)
}

/// Reads one line without showing it.
pub(super) fn hidden_line() -> io::Result<String> {
    let mut line = String::new();
    // Without Enter there is no answer.
    let mut end = Some(io::ErrorKind::UnexpectedEof);
    let _raw = Raw::keys()?;
    read(|input| {
        match input {
            Input::Key(Key::Enter) => end = None,
            Input::Key(Key::Interrupt) => end = Some(io::ErrorKind::Interrupted),
            Input::Key(Key::Backspace) => _ = line.pop(),
            Input::Key(Key::Char(sent)) => line.push(sent),
            _ => (),
        }
        end == Some(io::ErrorKind::UnexpectedEof)
    })?;
    end.map_or(Ok(line), |kind| Err(kind.into()))
}

#[cfg(unix)]
mod system {
    use super::{Input, Keys};
    use rustix::termios::{self, OptionalActions, Termios};
    use std::io::{self, BufRead};

    pub(super) type Modes = Termios;

    pub(super) fn modes() -> io::Result<Modes> {
        Ok(termios::tcgetattr(io::stdin())?)
    }

    pub(super) fn raw(_screen: bool) -> io::Result<()> {
        let mut modes = modes()?;
        modes.make_raw();
        Ok(termios::tcsetattr(
            io::stdin(),
            OptionalActions::Now,
            &modes,
        )?)
    }

    pub(super) fn restore(modes: &Modes) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, modes);
    }

    pub(super) fn size() -> Option<(u16, u16)> {
        let size = termios::tcgetwinsize(io::stdout()).ok()?;
        Some((size.ws_col, size.ws_row))
    }

    pub(super) fn read(mut take: impl FnMut(Input) -> bool) -> io::Result<()> {
        let mut keys = Keys::default();
        let mut terminal = io::stdin().lock();
        loop {
            let sent = match terminal.fill_buf() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                sent => sent?,
            };
            if sent.is_empty() {
                return Ok(());
            }
            let mut used = 0;
            let mut more = true;
            for &byte in sent {
                used += 1;
                // Every key with a meaning is ASCII.
                let sent = if byte.is_ascii() {
                    char::from(byte)
                } else {
                    char::REPLACEMENT_CHARACTER
                };
                more = keys.read(sent).is_none_or(|key| take(Input::Key(key)));
                if !more {
                    break;
                }
            }
            terminal.consume(used);
            if !more {
                return Ok(());
            }
            keys.pause();
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{Input, Keys};
    use std::io;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WINDOW_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo,
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
    };

    #[derive(Clone, Copy)]
    pub(super) struct Modes {
        input: u32,
        output: u32,
    }

    fn done(result: i32) -> io::Result<()> {
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    // The handles stay with the process, and these calls only read or write the given values.
    fn input() -> HANDLE {
        unsafe { GetStdHandle(STD_INPUT_HANDLE) }
    }

    fn output() -> HANDLE {
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }
    }

    pub(super) fn modes() -> io::Result<Modes> {
        let mode = |console| {
            let mut mode = 0;
            done(unsafe { GetConsoleMode(console, &mut mode) }).map(|()| mode)
        };
        Ok(Modes {
            input: mode(input())?,
            output: mode(output())?,
        })
    }

    pub(super) fn raw(screen: bool) -> io::Result<()> {
        let modes = modes()?;
        if screen {
            // A console that knows no escape sequences refuses this.
            let output_mode =
                modes.output | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            done(unsafe { SetConsoleMode(output(), output_mode) })?;
        }
        let input_mode = modes.input
            & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)
            | ENABLE_VIRTUAL_TERMINAL_INPUT
            | ENABLE_WINDOW_INPUT;
        done(unsafe { SetConsoleMode(input(), input_mode) })
    }

    pub(super) fn restore(modes: &Modes) {
        unsafe {
            SetConsoleMode(input(), modes.input);
            SetConsoleMode(output(), modes.output);
        }
    }

    pub(super) fn size() -> Option<(u16, u16)> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        done(unsafe { GetConsoleScreenBufferInfo(output(), &mut info) }).ok()?;
        let window = info.srWindow;
        let length = |from: i16, to: i16| u16::try_from(i32::from(to) - i32::from(from) + 1).ok();
        Some((
            length(window.Left, window.Right)?,
            length(window.Top, window.Bottom)?,
        ))
    }

    pub(super) fn read(mut take: impl FnMut(Input) -> bool) -> io::Result<()> {
        let mut keys = Keys::default();
        loop {
            let mut record = INPUT_RECORD::default();
            let mut count = 0;
            done(unsafe { ReadConsoleInputW(input(), &mut record, 1, &mut count) })?;
            if count == 0 {
                return Ok(());
            }
            // The event type says which part of the record Windows filled in.
            let (key, times) = match u32::from(record.EventType) {
                KEY_EVENT => {
                    let event = unsafe { record.Event.KeyEvent };
                    let unit = unsafe { event.uChar.UnicodeChar };
                    let sent = char::from_u32(unit.into()).unwrap_or(char::REPLACEMENT_CHARACTER);
                    if event.bKeyDown == 0 || unit == 0 {
                        (None, 0)
                    } else {
                        (keys.read(sent).map(Input::Key), event.wRepeatCount.max(1))
                    }
                }
                WINDOW_BUFFER_SIZE_EVENT => (Some(Input::Resized), 1),
                _ => (None, 0),
            };
            for _ in 0..times {
                if key.is_some_and(|key| !take(key)) {
                    return Ok(());
                }
            }
            let mut waiting = 0;
            if unsafe { GetNumberOfConsoleInputEvents(input(), &mut waiting) } == 0 || waiting == 0
            {
                keys.pause();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(parts: &[&str]) -> Vec<Key> {
        let mut keys = Keys::default();
        let mut found = Vec::new();
        for part in parts {
            found.extend(part.chars().filter_map(|sent| keys.read(sent)));
            keys.pause();
        }
        found
    }

    #[test]
    fn keys_are_read_whole_and_unknown_sequences_type_nothing() {
        use Key::*;
        assert_eq!(
            keys(&["q1\t\r\x7f\x08\x03é"]),
            [
                Char('q'),
                Char('1'),
                Tab,
                Enter,
                Backspace,
                Backspace,
                Interrupt,
                Char('é')
            ]
        );
        // Terminals send arrows in either form, and with modifiers.
        assert_eq!(
            keys(&["\x1b[A\x1bOB\x1b[1;5C\x1b[D"]),
            [Up, Down, Right, Left]
        );
        assert_eq!(keys(&["\x1b[", "A"]), [Up]);
        // Delete, F5, a mouse report, Alt+Q, and Ctrl+L.
        assert_eq!(keys(&["\x1b[3~\x1b[15~\x1b[<0;1;1M\x1bq\x0c"]), []);
        assert_eq!(keys(&["\x1b", "q"]), [Char('q')]);
    }

    #[test]
    fn leaving_undoes_all_that_entering_changed() {
        for mode in ENTER
            .split('\x1b')
            .filter_map(|code| code.strip_prefix("[?"))
        {
            let undone = if mode.ends_with('h') {
                mode.replace('h', "l")
            } else {
                mode.replace('l', "h")
            };
            assert!(LEAVE.contains(&format!("\x1b[?{undone}")), "{mode}");
        }
        // Without an open terminal there is nothing to undo.
        leave();
    }
}
