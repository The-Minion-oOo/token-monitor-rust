//! Lines of styled text that know how many cells a terminal gives them.

use super::term::{self, printable};
use std::fmt::Write as _;
use std::io;
use unicode_general_category::{GeneralCategory, get_general_category};

/// What a terminal can show, from what it says about itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Colors {
    None,
    Basic,
    Indexed,
    True,
}

impl Colors {
    pub(super) fn of(get: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| get(name).filter(|value| !value.is_empty());
        let is = |name, known: &[&str]| {
            set(name).is_some_and(|value| known.iter().any(|known| value.contains(known)))
        };
        if set("NO_COLOR").is_some() {
            Self::None
        } else if cfg!(windows)
            || is("COLORTERM", &["truecolor", "24bit"])
            || is("TERM_PROGRAM", &["iTerm", "vscode", "WezTerm", "ghostty"])
            || is("TERM", &["direct", "kitty", "ghostty", "alacritty"])
        {
            // Every Windows console that takes escape sequences knows all colors.
            Self::True
        } else if is("TERM", &["256"]) {
            Self::Indexed
        } else {
            Self::Basic
        }
    }

    /// Whether close shades can be told apart.
    pub(super) fn rich(self) -> bool {
        matches!(self, Self::Indexed | Self::True)
    }

    fn write(self, code: &mut String, rgb: u32, back: bool) {
        let [_, r, g, b] = rgb.to_be_bytes();
        let ground = if back { 48 } else { 38 };
        let _ = match self {
            Self::None => Ok(()),
            Self::True => write!(code, ";{ground};2;{r};{g};{b}"),
            Self::Indexed => {
                const STEPS: [i32; 6] = [0, 95, 135, 175, 215, 255];
                let step = |channel: u8| {
                    (0..6)
                        .min_by_key(|&at| (STEPS[at] - i32::from(channel)).abs())
                        .unwrap_or(0)
                };
                let index = 16 + 36 * step(r) + 6 * step(g) + step(b);
                write!(code, ";{ground};5;{index}")
            }
            Self::Basic => {
                let (low, high) = (r.min(g).min(b), r.max(g).max(b));
                // A pale color still has a hue. A gray has none.
                let spread = u32::from(high - low);
                let hue = |channel: u8, bit| {
                    let strong = u32::from(channel - low) * 10 > spread * 6;
                    if spread < 24 || strong { bit } else { 0 }
                };
                let color = hue(r, 1) + hue(g, 2) + hue(b, 4);
                let bright = if high >= 128 { 60 } else { 0 };
                let base = if back { 40 } else { 30 };
                write!(code, ";{}", base + bright + color)
            }
        };
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Style {
    pub(super) ink: Option<u32>,
    pub(super) back: Option<u32>,
    pub(super) bold: bool,
    pub(super) dim: bool,
    pub(super) underline: bool,
    pub(super) inverse: bool,
}

impl Style {
    pub(super) const PLAIN: Self = Self::ink_of(None);
    pub(super) const BOLD: Self = Self {
        bold: true,
        ..Self::PLAIN
    };

    pub(super) const fn ink(rgb: u32) -> Self {
        Self::ink_of(Some(rgb))
    }

    pub(super) const fn ink_of(ink: Option<u32>) -> Self {
        Self {
            ink,
            back: None,
            bold: false,
            dim: false,
            underline: false,
            inverse: false,
        }
    }

    pub(super) const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    fn write(self, out: &mut String, colors: Colors) {
        out.push_str("\x1b[0");
        for (on, code) in [
            (self.bold, ";1"),
            (self.dim, ";2"),
            (self.underline, ";4"),
            (self.inverse, ";7"),
        ] {
            if on {
                out.push_str(code);
            }
        }
        for (color, back) in [(self.ink, false), (self.back, true)] {
            if let Some(rgb) = color {
                colors.write(out, rgb, back);
            }
        }
        out.push('m');
    }
}

/// The ranges that Unicode calls wide or fullwidth, joined where only unassigned characters lie
/// between them.
const WIDE: [(u32, u32); 82] = [
    (0x1100, 0x115f),
    (0x231a, 0x231b),
    (0x2329, 0x232a),
    (0x23e9, 0x23ec),
    (0x23f0, 0x23f0),
    (0x23f3, 0x23f3),
    (0x25fd, 0x25fe),
    (0x2614, 0x2615),
    (0x2630, 0x2637),
    (0x2648, 0x2653),
    (0x267f, 0x267f),
    (0x268a, 0x268f),
    (0x2693, 0x2693),
    (0x26a1, 0x26a1),
    (0x26aa, 0x26ab),
    (0x26bd, 0x26be),
    (0x26c4, 0x26c5),
    (0x26ce, 0x26ce),
    (0x26d4, 0x26d4),
    (0x26ea, 0x26ea),
    (0x26f2, 0x26f3),
    (0x26f5, 0x26f5),
    (0x26fa, 0x26fa),
    (0x26fd, 0x26fd),
    (0x2705, 0x2705),
    (0x270a, 0x270b),
    (0x2728, 0x2728),
    (0x274c, 0x274c),
    (0x274e, 0x274e),
    (0x2753, 0x2755),
    (0x2757, 0x2757),
    (0x2795, 0x2797),
    (0x27b0, 0x27b0),
    (0x27bf, 0x27bf),
    (0x2b1b, 0x2b1c),
    (0x2b50, 0x2b50),
    (0x2b55, 0x2b55),
    (0x2e80, 0x303e),
    (0x3041, 0x3247),
    (0x3250, 0xa4c6),
    (0xa960, 0xa97c),
    (0xac00, 0xd7a3),
    (0xf900, 0xfaff),
    (0xfe10, 0xfe6b),
    (0xff01, 0xff60),
    (0xffe0, 0xffe6),
    (0x16fe0, 0x1b2fb),
    (0x1d300, 0x1d376),
    (0x1f004, 0x1f004),
    (0x1f0cf, 0x1f0cf),
    (0x1f18e, 0x1f18e),
    (0x1f191, 0x1f19a),
    (0x1f200, 0x1f320),
    (0x1f32d, 0x1f335),
    (0x1f337, 0x1f37c),
    (0x1f37e, 0x1f393),
    (0x1f3a0, 0x1f3ca),
    (0x1f3cf, 0x1f3d3),
    (0x1f3e0, 0x1f3f0),
    (0x1f3f4, 0x1f3f4),
    (0x1f3f8, 0x1f43e),
    (0x1f440, 0x1f440),
    (0x1f442, 0x1f4fc),
    (0x1f4ff, 0x1f53d),
    (0x1f54b, 0x1f54e),
    (0x1f550, 0x1f567),
    (0x1f57a, 0x1f57a),
    (0x1f595, 0x1f596),
    (0x1f5a4, 0x1f5a4),
    (0x1f5fb, 0x1f64f),
    (0x1f680, 0x1f6c5),
    (0x1f6cc, 0x1f6cc),
    (0x1f6d0, 0x1f6d2),
    (0x1f6d5, 0x1f6df),
    (0x1f6eb, 0x1f6ec),
    (0x1f6f4, 0x1f6fc),
    (0x1f7e0, 0x1f7f0),
    (0x1f90c, 0x1f93a),
    (0x1f93c, 0x1f945),
    (0x1f947, 0x1f9ff),
    (0x1fa70, 0x1faf8),
    (0x20000, 0x3fffd),
];

fn cells_of(letter: char) -> usize {
    let code = u32::from(letter);
    if code < 0x300 {
        return 1;
    }
    // The vowels and endings of a Korean syllable join its first letter.
    let joins = matches!(letter, '\u{1160}'..='\u{11ff}' | '\u{d7b0}'..='\u{d7ff}')
        || matches!(
            get_general_category(letter),
            GeneralCategory::NonspacingMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::Format
        );
    if joins {
        return 0;
    }
    let found = WIDE.partition_point(|&(_, last)| last < code);
    let wide = WIDE.get(found).is_some_and(|&(first, _)| first <= code);
    1 + usize::from(wide)
}

pub(super) fn cells(text: &str) -> usize {
    text.chars().map(cells_of).sum()
}

/// The start of a text that fits, with "…" in place of the rest.
pub(super) fn cut(text: &str, width: usize) -> String {
    if cells(text) <= width {
        return text.to_owned();
    }
    let Some(room) = width.checked_sub(1) else {
        return String::new();
    };
    let mut start = take(text.chars(), room);
    start.push('…');
    start
}

/// The start and the end of a text that is too long, because names often differ at the end.
pub(super) fn middle(text: &str, width: usize) -> String {
    if cells(text) <= width || width < 3 {
        return cut(text, width);
    }
    let end = take(text.chars().rev(), (width - 1) / 2);
    let start = take(text.chars(), width - 1 - cells(&end));
    let end: String = end.chars().rev().collect();
    format!("{start}…{end}")
}

fn take(letters: impl Iterator<Item = char>, room: usize) -> String {
    let mut used = 0;
    letters
        .take_while(|&letter| {
            used += cells_of(letter);
            used <= room
        })
        .collect()
}

/// `text` at the end of `width` cells.
pub(super) fn right(text: &str, width: usize) -> String {
    let text = cut(text, width);
    " ".repeat(width - cells(&text)) + &text
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Line(Vec<(String, Style)>);

impl Line {
    pub(super) fn new(text: &str, style: Style) -> Self {
        Self::default().and(text, style)
    }

    /// All text gets here before it gets to a terminal.
    pub(super) fn and(mut self, text: &str, style: Style) -> Self {
        let text = printable(text);
        if !text.is_empty() {
            self.0.push((text, style));
        }
        self
    }

    pub(super) fn then(mut self, other: Self) -> Self {
        self.0.extend(other.0);
        self
    }

    pub(super) fn space(self, width: usize) -> Self {
        self.and(&" ".repeat(width), Style::PLAIN)
    }

    pub(super) fn width(&self) -> usize {
        self.0.iter().map(|(text, _)| cells(text)).sum()
    }

    /// Cuts or fills the line, so that it takes exactly this many cells.
    pub(super) fn fill(mut self, width: usize) -> Self {
        let mut room = width;
        let mut parts = Vec::new();
        for (text, style) in self.0 {
            let length = cells(&text);
            if length > room {
                let text = cut(&text, room);
                room -= cells(&text);
                parts.push((text, style));
                break;
            }
            room -= length;
            parts.push((text, style));
        }
        self.0 = parts;
        self.space(room)
    }

    /// `end` stays whole at the end of the row, and this line gives way.
    pub(super) fn beside(self, end: Self, width: usize) -> Self {
        let end = if end.width() > width {
            end.fill(width)
        } else {
            end
        };
        let room = width - end.width();
        self.fill(room).then(end)
    }

    pub(super) fn on(mut self, back: Option<u32>) -> Self {
        for (_, style) in &mut self.0 {
            style.back = style.back.or(back);
        }
        self
    }

    /// The same text in other colors.
    pub(super) fn recolored(mut self, ink: fn(u32) -> u32, back: fn(u32) -> u32) -> Self {
        for (_, style) in &mut self.0 {
            style.ink = style.ink.map(ink);
            style.back = style.back.map(back);
        }
        self
    }

    #[cfg(test)]
    pub(super) fn text(&self) -> String {
        self.0.iter().map(|(text, _)| text.as_str()).collect()
    }

    #[cfg(test)]
    pub(super) fn parts(&self) -> &[(String, Style)] {
        &self.0
    }

    fn encode(&self, colors: Colors) -> String {
        let mut out = String::new();
        let mut last = Style::PLAIN;
        let mut column = 1;
        for (text, style) in &self.0 {
            if *style != last {
                style.write(&mut out, colors);
                last = *style;
            }
            out.push_str(text);
            column += cells(text);
            // Terminals disagree about the width of some characters. The next part starts at
            // its own column all the same.
            if !text.chars().all(|letter| u32::from(letter) < 0x300) {
                let _ = write!(out, "\x1b[{column}G");
            }
        }
        if last != Style::PLAIN {
            out.push_str("\x1b[0m");
        }
        out
    }
}

/// What the terminal shows now, so that only lines that changed are written again.
#[derive(Default)]
pub(super) struct Screen {
    size: (usize, usize),
    lines: Vec<String>,
}

impl Screen {
    /// What brings the terminal to `lines`, or nothing if it shows them already.
    fn update(&mut self, lines: &[Line], size: (usize, usize), colors: Colors) -> Option<String> {
        let (columns, rows) = size;
        let mut out = String::new();
        if self.size != size {
            self.size = size;
            self.lines.clear();
            out.push_str("\x1b[2J");
        }
        let next: Vec<_> = lines
            .iter()
            .take(rows)
            .map(|line| {
                if line.width() < columns {
                    line.encode(colors) + "\x1b[K"
                } else {
                    // Clearing to the end would take the last character with it.
                    line.clone().fill(columns).encode(colors)
                }
            })
            .collect();
        for row in 0..next.len().max(self.lines.len()) {
            let line = next.get(row).map_or("\x1b[K", String::as_str);
            if self.lines.get(row).map(String::as_str) != Some(line) {
                let _ = write!(out, "\x1b[{};1H{line}", row + 1);
            }
        }
        self.lines = next;
        // The terminal shows all of it at once if it can.
        (!out.is_empty()).then(|| format!("\x1b[?2026h{out}\x1b[?2026l"))
    }

    pub(super) fn draw(
        &mut self,
        lines: &[Line],
        size: (usize, usize),
        colors: Colors,
    ) -> io::Result<()> {
        self.update(lines, size, colors)
            .map_or(Ok(()), |out| term::print(&out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_from_a_name_reaches_the_terminal_as_a_command() {
        let name =
            "\x1b]0;owned\x07\u{9b}31mdev\r\n\u{202e}ice\u{200b}\u{2028}\u{feff}\u{ad} 1\u{7f}";
        assert_eq!(printable(name), "]0;owned31mdevice 1");
        let line = Line::new(name, Style::BOLD).and("ok", Style::PLAIN);
        let out = Screen::default()
            .update(&[line], (80, 24), Colors::True)
            .unwrap();
        let commands = out.split('\x1b').skip(1).map(|part| {
            let end = part.find(|c: char| c.is_ascii_alphabetic()).unwrap();
            &part[..=end]
        });
        let commands: Vec<_> = commands.collect();
        assert_eq!(
            commands,
            ["[?2026h", "[2J", "[1;1H", "[0;1m", "[0m", "[K", "[?2026l"]
        );
        assert!(!out.replace('\x1b', "").contains(char::is_control));
    }

    #[test]
    fn wide_text_is_cut_and_aligned_by_its_cells() {
        for (text, width) in [
            ("Token", 5),
            ("用量", 4),
            ("使用枠", 6),
            ("사용량", 6),
            ("ｱｲｳ", 3),
            ("Ａ１", 4),
            ("e\u{301}", 1),
            ("한", 2),
            ("\u{1112}\u{1161}\u{11ab}", 2),
            ("🚀", 2),
            ("●◐○│━▄⣿", 7),
        ] {
            assert_eq!(cells(text), width, "{text}");
        }
        assert_eq!(cut("用量總計", 8), "用量總計");
        assert_eq!(cut("用量總計", 7), "用量總…");
        assert_eq!(cut("用量總計", 6), "用量…");
        assert_eq!(cut("用量", 0), "");
        assert_eq!(middle("claude-sonnet-4-6", 11), "claud…t-4-6");
        assert_eq!(middle("生成された長い名前", 9), "生成…名前");
        assert_eq!(right("用量", 6), "  用量");
        let line = Line::new("生成された名前", Style::PLAIN);
        for width in 0..20 {
            assert_eq!(line.clone().fill(width).width(), width);
            let end = Line::new("12K", Style::PLAIN);
            assert_eq!(line.clone().beside(end, width).width(), width);
        }
    }

    #[test]
    fn only_lines_that_changed_are_written() {
        let line = |text: &str| Line::new(text, Style::ink(0xb7ead4));
        let mut screen = Screen::default();
        let size = (40, 10);
        assert!(
            screen
                .update(&[line("one"), line("two")], size, Colors::True)
                .is_some()
        );
        assert_eq!(
            screen.update(&[line("one"), line("two")], size, Colors::True),
            None
        );
        let next = screen
            .update(&[line("one"), line("三")], size, Colors::True)
            .unwrap();
        // The width of the character is stated, so a terminal that disagrees stays aligned.
        assert_eq!(
            next,
            "\x1b[?2026h\x1b[2;1H\x1b[0;38;2;183;234;212m三\x1b[3G\x1b[0m\x1b[K\x1b[?2026l"
        );
        let fewer = screen.update(&[line("one")], size, Colors::True).unwrap();
        assert_eq!(fewer, "\x1b[?2026h\x1b[2;1H\x1b[K\x1b[?2026l");
        // Another size may have moved everything.
        let resized = screen.update(&[line("one")], (3, 1), Colors::True).unwrap();
        assert!(resized.contains("\x1b[2J") && resized.contains("one"));
        assert!(!resized.contains("\x1b[K"));
    }

    #[test]
    fn colors_follow_what_the_terminal_says() {
        let colors = |values: &[(&str, &str)]| {
            Colors::of(|name| {
                let found = values.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(
            colors(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")]),
            Colors::None
        );
        assert_eq!(colors(&[("COLORTERM", "24bit")]), Colors::True);
        if !cfg!(windows) {
            assert_eq!(colors(&[("NO_COLOR", "")]), Colors::Basic);
            let terminal = [
                ("TERM_PROGRAM", "Apple_Terminal"),
                ("TERM", "xterm-256color"),
            ];
            assert_eq!(colors(&terminal), Colors::Indexed);
        }
        let style = Style {
            back: Some(0x204441),
            ..Style::ink(0xb7ead4).bold()
        };
        for (colors, code) in [
            (Colors::None, "\x1b[0;1m"),
            (Colors::Basic, "\x1b[0;1;92;46m"),
            (Colors::Indexed, "\x1b[0;1;38;5;152;48;5;23m"),
            (Colors::True, "\x1b[0;1;38;2;183;234;212;48;2;32;68;65m"),
        ] {
            let mut out = String::new();
            style.write(&mut out, colors);
            assert_eq!(out, code);
        }
    }
}
