//! The terminal itself: the keys it sends, its size, and how it gets back to normal.

use std::io::{self, IsTerminal, Write};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};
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
    /// The answer to `ask_background`: whether the background is light.
    Background(bool),
}

/// Turns what a terminal sends into keys. An arrow arrives as several characters.
struct Keys {
    state: State,
    /// Nothing followed the last character for a moment.
    paused: bool,
    /// Until then an answer about the background can come in parts. None is expected otherwise.
    answer_until: Option<Instant>,
}

/// How long after the question, or after a part of the answer, more of it can come.
const ANSWER: Duration = Duration::from_secs(1);

#[derive(Default)]
enum State {
    #[default]
    Plain,
    Escape,
    Sequence,
    /// What the terminal says about itself.
    Report(String),
    /// An escape character in it, which starts its end.
    ReportEnd(String),
}

/// A terminal says no more than this about a color.
const REPORT: usize = 64;

impl Keys {
    /// `asked` tells that the background was just asked for.
    fn new(asked: bool, now: Instant) -> Self {
        Self {
            state: State::Plain,
            paused: false,
            answer_until: asked.then(|| now + ANSWER),
        }
    }

    fn read(&mut self, sent: char, now: Instant) -> Option<Input> {
        if std::mem::take(&mut self.paused) && !self.continues(sent, now) {
            self.state = State::Plain;
        }
        let input = self.state.read(sent);
        match &self.state {
            // An answer takes as long as it takes, one part after the other.
            State::Report(text) | State::ReportEnd(text) if !text.is_empty() => {
                self.answer_until = Some(now + ANSWER);
            }
            _ if matches!(input, Some(Input::Background(_))) => self.answer_until = None,
            _ => (),
        }
        input
    }

    /// Whether a character after a pause can belong to what came before it.
    fn continues(&self, sent: char, now: Instant) -> bool {
        let expected = self.answer_until.is_some_and(|until| now < until);
        match &self.state {
            // Escape is also a key, and so is Alt with a bracket. Only an answer goes on like
            // this, so the next key is never taken for a part of it.
            State::Escape => expected && sent == ']',
            State::Report(text) if text.is_empty() => expected && sent == '1',
            State::Report(_) | State::ReportEnd(_) => expected,
            State::Plain | State::Sequence => true,
        }
    }

    /// Nothing follows for now.
    fn pause(&mut self) {
        self.paused = true;
    }
}

impl State {
    fn read(&mut self, sent: char) -> Option<Input> {
        let state = std::mem::take(self);
        match (state, sent) {
            (Self::Report(text), '\x07') | (Self::ReportEnd(text), '\\') => {
                return light(&text).map(Input::Background);
            }
            (Self::Report(text), '\x1b') => *self = Self::ReportEnd(text),
            (Self::ReportEnd(_), sent) => {
                *self = Self::Escape;
                return self.read(sent);
            }
            // One that never ends can't keep the user from leaving.
            (Self::Report(text), sent) if sent != '\x03' && text.len() < REPORT => {
                *self = Self::Report(text + sent.encode_utf8(&mut [0; 4]));
            }
            (Self::Escape, ']') => *self = Self::Report(String::new()),
            (state, sent) => return self.key(state, sent).map(Input::Key),
        }
        None
    }

    fn key(&mut self, state: Self, sent: char) -> Option<Key> {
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
            (_, '\x03') => return Some(Key::Interrupt),
            (Self::Plain, '\t') => return Some(Key::Tab),
            (Self::Plain, '\r' | '\n') => return Some(Key::Enter),
            (Self::Plain, '\x08' | '\x7f') => return Some(Key::Backspace),
            (Self::Plain, sent) if sent.is_control() => (),
            (Self::Plain, sent) => return Some(Key::Char(sent)),
            _ => (),
        }
        None
    }
}

/// Asks for the color behind the text. A terminal that doesn't know the question stays silent.
pub(super) fn ask_background() -> io::Result<()> {
    print("\x1b]11;?\x1b\\")
}

/// Whether a color is light, as in `11;rgb:ffff/ffff/ffff`. Terminals send one to four digits.
fn light(report: &str) -> Option<bool> {
    let color = report.strip_prefix("11;rgb")?.split_once(':')?.1;
    let mut parts = color.split('/').map(|part| {
        let full = 16_u32.checked_pow(u32::try_from(part.len()).ok()?)?;
        let value = u32::from_str_radix(part, 16).ok()?;
        Some(f64::from(value) / f64::from(full.checked_sub(1).filter(|&full| full > 0)?))
    });
    let mut next = || parts.next().flatten();
    let (red, green, blue) = (next()?, next()?, next()?);
    Some(is_light([red, green, blue]))
}

fn is_light([red, green, blue]: [f64; 3]) -> bool {
    0.299 * red + 0.587 * green + 0.114 * blue > 0.5
}

/// What the old Windows console says about its background. It doesn't know the question above.
pub(super) fn console_is_light() -> bool {
    #[cfg(windows)]
    return system::background().is_some_and(is_light);
    #[cfg(unix)]
    false
}

/// Whether a person can answer here. Anything else gets plain lines.
pub(super) fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var_os("CI").is_none_or(|ci| ci.is_empty())
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
        && system::modes().is_ok()
}

/// Whether a screen reader is running, as far as the system tells.
pub(super) fn is_read_aloud() -> bool {
    #[cfg(windows)]
    return system::has_screen_reader();
    #[cfg(unix)]
    false
}

/// What to undo, and what to print for it. It is kept here so that a panic on any thread can do it
/// too.
static OPEN: Mutex<Option<(system::Modes, &str)>> = Mutex::new(None);

fn opened() -> MutexGuard<'static, Option<(system::Modes, &'static str)>> {
    OPEN.lock().unwrap_or_else(|poison| poison.into_inner())
}

// Lines never wrap, and nothing is left in the scrollback.
const ENTER: &str = "\x1b[?1049h\x1b[?7l\x1b[?25l\x1b[2J";
const LEAVE: &str = "\x1b[0m\x1b[?2026l\x1b[?7h\x1b[?25h\x1b[?1049l";

// The same for a few lines below the others.
const ENTER_LINES: &str = "\x1b[?7l\x1b[?25l";
const LEAVE_LINES: &str = "\x1b[0m\x1b[?7h\x1b[?25h";

/// Sends each key at once and shows none of them until this is dropped.
pub(super) struct Raw;

impl Raw {
    /// Only for the keys, as for a secret.
    pub(super) fn keys() -> io::Result<Self> {
        Self::enter(false)
    }

    /// The whole terminal, with what was in it before kept aside.
    pub(super) fn screen() -> io::Result<Self> {
        Self::draw(ENTER, LEAVE)
    }

    /// Lines that are drawn again, below what is there.
    pub(super) fn lines() -> io::Result<Self> {
        Self::draw(ENTER_LINES, LEAVE_LINES)
    }

    fn draw(enter: &str, leave: &'static str) -> io::Result<Self> {
        let raw = Self::enter(true)?;
        // Only now is there something to leave. A console without escape sequences never gets one.
        if let Some((_, print)) = &mut *opened() {
            *print = leave;
        }
        print(enter)?;
        Ok(raw)
    }

    fn enter(draws: bool) -> io::Result<Self> {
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
        *opened() = Some((modes, ""));
        let raw = Self;
        system::raw(draws)?;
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
    opened().is_some()
}

pub(super) fn leave() {
    let open = opened().take();
    if let Some((modes, leave)) = open {
        if !leave.is_empty() {
            let _ = print(leave);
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

/// Waits for keys until `take` returns false or the terminal is gone. `asked` tells that
/// `ask_background` comes right after this starts.
pub(super) fn read(asked: bool, take: impl FnMut(Input) -> bool) -> io::Result<()> {
    system::read(Keys::new(asked, Instant::now()), take)
}

/// Reads one line without showing it.
pub(super) fn hidden_line() -> io::Result<String> {
    let mut line = String::new();
    // Without Enter there is no answer.
    let mut end = Some(io::ErrorKind::UnexpectedEof);
    let _raw = Raw::keys()?;
    read(false, |input| {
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
    use std::time::Instant;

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

    pub(super) fn read(mut keys: Keys, mut take: impl FnMut(Input) -> bool) -> io::Result<()> {
        let mut terminal = io::stdin().lock();
        loop {
            let sent = match terminal.fill_buf() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                sent => sent?,
            };
            if sent.is_empty() {
                return Ok(());
            }
            let now = Instant::now();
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
                more = keys.read(sent, now).is_none_or(&mut take);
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
    use std::time::Instant;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, CONSOLE_SCREEN_BUFFER_INFOEX, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
        ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
        GetConsoleMode, GetConsoleScreenBufferInfo, GetConsoleScreenBufferInfoEx,
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETSCREENREADER, SystemParametersInfoW};

    #[derive(Clone, Copy, Debug, PartialEq)]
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
            | if screen {
                ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT
            } else {
                // A secret can be typed in an old console too, which refuses these.
                0
            };
        done(unsafe { SetConsoleMode(input(), input_mode) })
    }

    pub(super) fn restore(modes: &Modes) {
        unsafe {
            SetConsoleMode(input(), modes.input);
            SetConsoleMode(output(), modes.output);
        }
    }

    pub(super) fn has_screen_reader() -> bool {
        let mut runs = 0_i32;
        // The call writes one BOOL to the given place.
        let read =
            unsafe { SystemParametersInfoW(SPI_GETSCREENREADER, 0, (&raw mut runs).cast(), 0) };
        read != 0 && runs != 0
    }

    pub(super) fn background() -> Option<[f64; 3]> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFOEX {
            cbSize: size_of::<CONSOLE_SCREEN_BUFFER_INFOEX>() as u32,
            ..Default::default()
        };
        done(unsafe { GetConsoleScreenBufferInfoEx(output(), &mut info) }).ok()?;
        let color = info.ColorTable[usize::from(info.wAttributes >> 4 & 15)];
        let [red, green, blue, _] = color.to_le_bytes();
        Some([red, green, blue].map(|part| f64::from(part) / 255.0))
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

    pub(super) fn read(mut keys: Keys, mut take: impl FnMut(Input) -> bool) -> io::Result<()> {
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
                        (keys.read(sent, Instant::now()), event.wRepeatCount.max(1))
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
        let now = Instant::now();
        let mut keys = Keys::new(false, now);
        let mut found = Vec::new();
        for part in parts {
            let sent = part.chars().filter_map(|sent| keys.read(sent, now));
            found.extend(sent.filter_map(|input| match input {
                Input::Key(key) => Some(key),
                _ => None,
            }));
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
        assert_eq!(keys(&["\x1b]", "q"]), [Char('q')]);
    }

    #[test]
    fn the_answer_about_the_background_types_nothing() {
        let read = |sent: &str| {
            let now = Instant::now();
            let mut keys = Keys::new(false, now);
            sent.chars()
                .filter_map(|sent| keys.read(sent, now))
                .collect::<Vec<_>>()
        };
        let after = |light| vec![Input::Background(light), Input::Key(Key::Char('q'))];
        assert_eq!(read("\x1b]11;rgb:ffff/ffff/ffff\x1b\\q"), after(true));
        assert_eq!(read("\x1b]11;rgb:fd/f6/e3\x07q"), after(true));
        assert_eq!(read("\x1b]11;rgba:1e1e/1e1e/2e2e/ffff\x07q"), after(false));
        // Other answers and damaged ones say nothing.
        for other in [
            "10;rgb:ff/ff/ff",
            "11;#ffffff",
            "11;rgb://",
            "11;rgb:ff/ff",
            "1;c",
        ] {
            let keys = read(&format!("\x1b]{other}\x07q"));
            assert_eq!(keys, [Input::Key(Key::Char('q'))], "{other}");
        }
        // One without an end takes neither Ctrl+C nor all that follows.
        assert_eq!(read("\x1b]11;\x03"), [Input::Key(Key::Interrupt)]);
        let long = read(&format!("\x1b]{}q", "x".repeat(REPORT + 1)));
        assert_eq!(long.last(), Some(&Input::Key(Key::Char('q'))));
        assert_eq!(read("\x1b]11;\x1b[A"), [Input::Key(Key::Up)]);
    }

    /// Reads parts that arrive the given milliseconds after the question.
    fn arriving(parts: &[(u64, &str)]) -> Vec<Input> {
        let start = Instant::now();
        let mut keys = Keys::new(true, start);
        let mut found = Vec::new();
        for (after, part) in parts {
            let now = start + Duration::from_millis(*after);
            found.extend(part.chars().filter_map(|sent| keys.read(sent, now)));
            keys.pause();
        }
        found
    }

    #[test]
    fn an_answer_in_parts_types_nothing() {
        let answer = "\x1b]11;rgb:ffff/ffff/ffff\x1b\\";
        let key = |sent| Input::Key(Key::Char(sent));
        for at in 1..answer.len() {
            let (first, rest) = answer.split_at(at);
            let read = arriving(&[(20, first), (60, rest), (90, "q")]);
            assert_eq!(read, [Input::Background(true), key('q')], "{first:?}");
        }
        // Once it began, each part has a second of its own.
        let mut after = 0;
        let mut slow = Vec::new();
        for at in 0..answer.len() {
            after += if at < 3 { 300 } else { 900 };
            slow.push((after, &answer[at..=at]));
        }
        assert_eq!(arriving(&slow), [Input::Background(true)]);
    }

    #[test]
    fn no_key_is_lost_while_an_answer_can_come_or_after_it() {
        let key = |sent| Input::Key(Key::Char(sent));
        let answer = "\x1b]11;rgb:00/00/00\x07";
        for (parts, expected) in [
            // Escape is a key too, and what follows it is the next one.
            (vec![(10, "\x1b"), (20, "q")], vec![key('q')]),
            (vec![(10, "\x1b]"), (20, "q")], vec![key('q')]),
            (
                vec![(10, "2"), (20, "\x1b"), (30, "3")],
                vec![key('2'), key('3')],
            ),
            // The answer came, or it never does.
            (
                vec![(10, answer), (20, "\x1b"), (30, "]"), (40, "1")],
                vec![Input::Background(false), key(']'), key('1')],
            ),
            (
                vec![(1_000, "\x1b"), (1_010, "]"), (1_020, "1")],
                vec![key(']'), key('1')],
            ),
            // One that stops in the middle holds the keys for a second only.
            (vec![(10, "\x1b]11;rgb:"), (1_010, "q")], vec![key('q')]),
        ] {
            assert_eq!(arriving(&parts), expected, "{parts:?}");
        }
    }

    #[test]
    fn leaving_undoes_all_that_entering_changed() {
        for (enter, leave) in [(ENTER, LEAVE), (ENTER_LINES, LEAVE_LINES)] {
            for mode in enter
                .split('\x1b')
                .filter_map(|code| code.strip_prefix("[?"))
            {
                let undone = if mode.ends_with('h') {
                    mode.replace('h', "l")
                } else {
                    mode.replace('l', "h")
                };
                assert!(leave.contains(&format!("\x1b[?{undone}")), "{mode}");
            }
        }
        // Without an open terminal there is nothing to undo.
        leave();
    }

    /// Runs only in the hidden console of the next test.
    #[cfg(windows)]
    #[test]
    fn a_program_in_a_hidden_console() {
        use windows_sys::Win32::System::Console::{
            CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, GetStdHandle, STD_OUTPUT_HANDLE,
            SetConsoleTextAttribute,
        };

        let Ok(end) = std::env::var(CHILD) else {
            return;
        };
        for (colors, light) in [(0xf0, true), (0x07, false)] {
            assert_ne!(
                unsafe { SetConsoleTextAttribute(GetStdHandle(STD_OUTPUT_HANDLE), colors) },
                0
            );
            assert_eq!(console_is_light(), light);
        }
        let modes = || system::modes().unwrap();
        let before = modes();
        if end == "pick" {
            let choice = super::super::picker::pick(&["one", "two", "three"], 0);
            assert_eq!(modes(), before);
            println!("generated choice {choice:?}");
            return;
        }
        let raw = Raw::screen().unwrap();
        assert!(open() && modes() != before);
        print("generated screen").unwrap();
        if end == "crash" {
            let task = std::thread::spawn(|| panic!("generated crash"));
            assert!(task.join().is_err());
            assert!(!open());
            assert_eq!(modes(), before);
            // The rest goes on, and has nothing more to undo.
            drop(raw);
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let shutdown = crate::standalone::Shutdown::new(true).unwrap();
            if end == "break" {
                assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) }, 0);
            }
            print("generated wait").unwrap();
            shutdown.requested().await.unwrap();
        });
        drop(raw);
        assert!(!open());
        if end == "break" {
            assert_eq!(modes(), before);
        }
    }

    #[cfg(windows)]
    const CHILD: &str = "TOKEN_MONITOR_TEST_TERMINAL";

    #[cfg(windows)]
    #[test]
    fn a_crash_and_every_way_to_end_give_the_terminal_back() {
        for end in ["crash", "break", "close"] {
            let (code, shown) = in_a_hidden_console(end);
            let at = |part: &str| shown.find(part);
            assert_eq!(code, 0, "{end}: {shown:?}");
            assert!(
                at("generated screen") > at("\x1b[?1049h"),
                "{end}: {shown:?}"
            );
            assert!(
                at("\x1b[?1049l") > at("generated screen"),
                "{end}: {shown:?}"
            );
            if end == "crash" {
                // The message is on the screen that stays.
                assert!(at("generated crash") > at("\x1b[?1049l"), "{shown:?}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_choice_with_the_arrow_keys_gives_the_terminal_back() {
        let (code, shown) = in_a_hidden_console("pick");
        assert_eq!(code, 0, "{shown:?}");
        assert!(shown.contains("generated choice Ok(Some(1))"), "{shown:?}");
        assert!(shown.contains("> 1  one"), "{shown:?}");
        assert!(!shown.contains("\x1b[?1049h"), "{shown:?}");
    }

    /// Runs the test above in a pseudo console, which has no window. Returns how it ended and all
    /// that it showed.
    #[cfg(windows)]
    fn in_a_hidden_console(end: &str) -> (u32, String) {
        use std::io::Read;
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::FromRawHandle;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::Console::{
            COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON,
        };
        use windows_sys::Win32::System::Pipes::CreatePipe;
        use windows_sys::Win32::System::Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        };

        let wide = |text: &std::ffi::OsStr| text.encode_wide().collect::<Vec<u16>>();
        let mut environment = Vec::new();
        let own = (CHILD.into(), end.into());
        for (name, value) in std::env::vars_os().chain([own]) {
            environment.extend(wide(&name));
            environment.push(u16::from(b'='));
            environment.extend(wide(&value));
            environment.push(0);
        }
        environment.push(0);
        let program = std::env::current_exe().unwrap();
        let mut command = wide(
            format!(
                "\"{}\" --exact agent::term::tests::a_program_in_a_hidden_console --nocapture",
                program.display()
            )
            .as_ref(),
        );
        command.push(0);
        let pipe = || {
            let (mut read, mut write): (HANDLE, HANDLE) = (null_mut(), null_mut());
            assert_ne!(unsafe { CreatePipe(&mut read, &mut write, null(), 0) }, 0);
            (read, write)
        };
        let ((console_input, keys), (screen, console_output)) = (pipe(), pipe());
        // Every pointer below stays valid for the call that gets it, and every handle is closed
        // once.
        unsafe {
            let mut console: HPCON = 0;
            let size = COORD { X: 80, Y: 24 };
            let made = CreatePseudoConsole(size, console_input, console_output, 0, &mut console);
            assert_eq!(made, 0);
            CloseHandle(console_input);
            CloseHandle(console_output);
            let shown = std::sync::Arc::new(Mutex::new(Vec::new()));
            let reader = {
                let shown = shown.clone();
                let mut screen = std::fs::File::from_raw_handle(screen);
                std::thread::spawn(move || {
                    let mut part = [0; 4096];
                    while let Ok(read @ 1..) = screen.read(&mut part) {
                        shown.lock().unwrap().extend_from_slice(&part[..read]);
                    }
                })
            };
            let mut room = 0;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut room);
            let mut attributes = vec![0_usize; room.div_ceil(size_of::<usize>())];
            let attributes = attributes.as_mut_ptr().cast();
            assert_ne!(
                InitializeProcThreadAttributeList(attributes, 1, 0, &mut room),
                0
            );
            let attribute = PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize;
            let value = console as *const std::ffi::c_void;
            let length = size_of::<HPCON>();
            let set = UpdateProcThreadAttribute(
                attributes,
                0,
                attribute,
                value,
                length,
                null_mut(),
                null(),
            );
            assert_ne!(set, 0);
            let mut start = STARTUPINFOEXW::default();
            start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // Otherwise it would write to where this test does.
            start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            start.lpAttributeList = attributes;
            let mut process = PROCESS_INFORMATION::default();
            let started = CreateProcessW(
                null(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                null(),
                &start.StartupInfo,
                &mut process,
            );
            assert_ne!(started, 0, "{}", io::Error::last_os_error());
            let text = || String::from_utf8_lossy(&shown.lock().unwrap()).into_owned();
            let ready = match end {
                "close" => "generated wait",
                "pick" => "Enter",
                _ => "",
            };
            for _ in 0..600 {
                if text().contains(ready) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if end == "pick" {
                let mut keys = std::mem::ManuallyDrop::new(std::fs::File::from_raw_handle(keys));
                keys.write_all(b"\x1b[B\r").unwrap();
            }
            if end != "close" {
                WaitForSingleObject(process.hProcess, 30_000);
            }
            // This tells whatever is left in the console to end.
            ClosePseudoConsole(console);
            WaitForSingleObject(process.hProcess, 30_000);
            let mut code = 0;
            assert_ne!(GetExitCodeProcess(process.hProcess, &mut code), 0);
            DeleteProcThreadAttributeList(attributes);
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
            CloseHandle(keys);
            reader.join().unwrap();
            (code, text())
        }
    }
}
