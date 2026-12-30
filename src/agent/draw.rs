//! The parts that both dashboards are built from.

use super::screen::{Colors, Line, Style, cells, middle, right};
use super::summary::{Period, Share, Trend};
use super::words::Word;
use crate::language::{Language, fixed};
use chrono::Months;

pub(super) const MINT: u32 = 0xb7ead4;
pub(super) const DANGER: u32 = 0xf47788;
pub(super) const WARNING: u32 = 0xf1d973;
pub(super) const NEUTRAL: u32 = 0x929eac;
const FAINT: u32 = 0x4b5d73;
const TAB_BACK: u32 = 0x204441;
pub(super) const ROW_BACK: u32 = 0x183943;

/// The color of a text or a mark on a light background. Its hue stays, and it gets dark enough to
/// read.
fn dark_ink(rgb: u32) -> u32 {
    if rgb == FAINT {
        return 0xb8c4d0;
    }
    let linear = |channel: u8| {
        let channel = f64::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    let [_, red, green, blue] = rgb.to_be_bytes().map(linear);
    let luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    // 5.5 to 1 on white, and still over 4.5 on a cream or a pale mint.
    let part = (0.14 / luminance).min(1.0);
    let channel = |value: f64| {
        let value = value * part;
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u32
    };
    channel(red) << 16 | channel(green) << 8 | channel(blue)
}

fn pale_back(rgb: u32) -> u32 {
    match rgb {
        TAB_BACK => 0xdcf3ea,
        _ => 0xdfeff4,
    }
}

/// The same picture for a light background.
pub(super) fn on_light(line: Line) -> Line {
    line.recolored(dark_ink, pale_back)
}

/// How everything looks in this terminal.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub(super) colors: Colors,
    /// Only characters that the fonts of the old Windows console and of a Linux console have.
    pub(super) simple: bool,
    pub(super) framed: bool,
    pub(super) outline: bool,
    /// The colors are chosen for a dark background and change for a light one.
    pub(super) light: bool,
    pub(super) language: Language,
}

pub(super) fn plain(text: &str) -> Line {
    Line::new(text, Style::PLAIN)
}

pub(super) fn bold(text: &str) -> Line {
    Line::new(text, Style::BOLD)
}

pub(super) fn ink(text: &str, rgb: u32) -> Line {
    Line::new(text, Style::ink(rgb))
}

pub(super) fn percent(tokens: u64, total: u64) -> String {
    match (tokens as f64 / total.max(1) as f64 * 100.0).round() as u64 {
        0 => "<1%".to_owned(),
        share => format!("{share}%"),
    }
}

impl Look {
    pub(super) fn say(&self, word: Word) -> &'static str {
        word.of(self.language)
    }

    pub(super) fn secondary(&self) -> Style {
        self.receding(0xacbacb)
    }

    /// Rules and empty tracks, which stay behind the data.
    pub(super) fn faint(&self) -> Style {
        self.receding(FAINT)
    }

    fn receding(&self, rgb: u32) -> Style {
        if self.colors.rich() {
            Style::ink(rgb)
        } else {
            Style {
                dim: true,
                ..Style::PLAIN
            }
        }
    }

    pub(super) fn muted(&self, text: &str) -> Line {
        Line::new(text, self.secondary())
    }

    pub(super) fn swatch(&self, color: Option<u32>) -> Line {
        Line::new("■ ", Style::ink_of(color))
    }

    /// The selected one of several views.
    pub(super) fn tab(&self, name: &str, active: bool) -> Line {
        let name = format!(" {name} ");
        if !active {
            return self.muted(&name);
        }
        let style = if self.colors.rich() {
            Style {
                back: Some(TAB_BACK),
                ..Style::ink(0xaff2d7).bold()
            }
        } else {
            Style {
                inverse: true,
                ..Style::PLAIN
            }
        };
        Line::new(&name, style)
    }

    pub(super) fn number(&self, count: u64) -> String {
        self.language.count(count)
    }

    /// A count as in 12.5K, with one decimal at most.
    pub(super) fn compact(&self, count: u64) -> String {
        if count < 1_000 {
            return count.to_string();
        }
        let units = [
            (1_000, "K"),
            (1_000_000, "M"),
            (1_000_000_000, "B"),
            (1_000_000_000_000, "T"),
        ];
        let tenths = |unit: u64| fixed(count as f64 / unit as f64, 10);
        // What would round to 1000 K is 1 M.
        let unit = units
            .iter()
            .find(|(unit, _)| tenths(*unit) < 10_000)
            .unwrap_or(&units[3]);
        let tenths = tenths(unit.0);
        let decimal = match tenths % 10 {
            0 => String::new(),
            digit => self.language.decimal(format!(".{digit}")),
        };
        format!("{}{decimal}{}", tenths / 10, unit.1)
    }

    pub(super) fn cost(&self, cost: Option<f64>, unpriced: u64) -> String {
        let Some(cost) = cost.filter(|&cost| unpriced == 0 || cost > 0.0) else {
            return "—".to_owned();
        };
        let digits = if cost > 0.0 && cost < 0.01 { 4 } else { 2 };
        let more = if unpriced > 0 { " + ?" } else { "" };
        format!("${}{more}", self.language.money(cost, digits))
    }

    /// A box with a title. Without its frame it takes the same room, so nothing moves.
    pub(super) fn panel(
        &self,
        title: Line,
        hint: &str,
        width: usize,
        body: impl IntoIterator<Item = Line>,
    ) -> Vec<Line> {
        let [left, end, bottom_left, bottom_right] = match (self.framed, self.simple) {
            (false, _) => ["  ", "  ", "", ""],
            (true, false) => ["╭─ ", "─╮", "╰", "╯"],
            (true, true) => ["┌─ ", "─┐", "└", "┘"],
        };
        let faint = self.faint();
        let hint = if hint.is_empty() {
            Line::default()
        } else {
            self.muted(&format!(" {hint} "))
        };
        let hint = hint.and(end, faint);
        let room = width.saturating_sub(hint.width() + cells(left) + 1);
        let title = if title.width() > room {
            title.fill(room)
        } else {
            title
        };
        let start = Line::new(left, faint).then(title).space(1);
        let rule = width.saturating_sub(start.width() + hint.width());
        let rule = if self.framed { "─" } else { " " }.repeat(rule);
        let mut lines = vec![start.and(&rule, faint).beside(hint, width)];
        let side = if self.framed { "│" } else { " " };
        lines.extend(body.into_iter().map(|line| {
            Line::new(side, faint)
                .space(1)
                .then(line.fill(width.saturating_sub(4)))
                .space(1)
                .and(side, faint)
        }));
        let rule = "─".repeat(width.saturating_sub(2));
        lines.push(if self.framed {
            Line::new(&format!("{bottom_left}{rule}{bottom_right}"), faint)
        } else {
            Line::default()
        });
        lines
    }

    pub(super) fn heading(&self, text: &str, primary: bool) -> Line {
        let color = if primary { MINT } else { 0xc3d1e1 };
        Line::new(text, Style::ink(color).bold())
    }

    pub(super) fn meter(&self, part: f64, width: usize, color: Option<u32>) -> Line {
        let filled = if part > 0.0 {
            ((part * width as f64).round() as usize).clamp(1, width.max(1))
        } else {
            0
        };
        let (bar, track) = match (self.simple, self.colors.rich()) {
            (true, _) => ("═", "─"),
            (false, true) => ("━", "━"),
            (false, false) => ("━", "─"),
        };
        Line::new(&bar.repeat(filled), Style::ink_of(color))
            .and(&track.repeat(width.saturating_sub(filled)), self.faint())
    }

    /// The shares of a total, side by side.
    fn strip(&self, items: &[(u64, Option<u32>)], width: usize) -> Line {
        let total: u128 = items.iter().map(|(tokens, _)| u128::from(*tokens)).sum();
        // Two neighbors of the same color need a gap between them.
        let apart = !self.colors.rich() || items.windows(2).any(|pair| pair[0].1 == pair[1].1);
        let gap = usize::from(apart);
        let room = width.saturating_sub(gap * items.len().saturating_sub(1));
        let mut line = Line::default();
        let (mut used, mut end) = (0_u128, 0);
        for (index, (tokens, color)) in items.iter().enumerate() {
            used += u128::from(*tokens);
            let after = items.len() - index - 1;
            let share = used as f64 / total.max(1) as f64;
            let next = ((room as f64 * share).round() as usize)
                .min(room.saturating_sub(after))
                .max(end + 1);
            if index > 0 {
                line = line.space(gap);
            }
            line = line.and(&"▄".repeat(next - end), Style::ink_of(*color));
            end = next;
        }
        line
    }

    /// The tools of a period as a strip with a legend, which name the same groups.
    pub(super) fn mix(&self, period: &Period, width: usize) -> [Line; 2] {
        let mut items: Vec<_> = period.tools.iter().take(3).cloned().collect();
        let sum = |rows: &[Share]| rows.iter().map(|row| row.tokens).sum::<u64>();
        let mut rest = sum(period.tools.get(3..).unwrap_or_default());
        let entry = |label: &str, tokens| cells(label) + percent(tokens, period.total).len() + 5;
        while items.len() > 1 {
            let named: usize = items.iter().map(|row| entry(&row.label, row.tokens)).sum();
            let other = if rest > 0 {
                entry(self.say(Word::Other), rest)
            } else {
                0
            };
            if named + other <= width + 2 {
                break;
            }
            rest += items.pop().map_or(0, |row| row.tokens);
        }
        if rest > 0 {
            items.push(Share {
                label: self.say(Word::Other).to_owned(),
                tokens: rest,
                color: Some(NEUTRAL),
                id: None,
            });
        }
        let strip: Vec<_> = items.iter().map(|row| (row.tokens, row.color)).collect();
        let legend = items.iter().map(|row| {
            self.swatch(row.color)
                .and(&row.label, Style::PLAIN)
                .then(self.muted(&format!(" {}", percent(row.tokens, period.total))))
        });
        [self.strip(&strip, width), spread(legend.collect(), width)]
    }

    /// The kinds of tokens, and how much of the input came from a cache.
    pub(super) fn anatomy(&self, period: &Period, width: usize) -> [Line; 2] {
        let [input, read, write, output, unknown] = period.parts;
        let kinds = [
            (input, Word::Input, Word::Input, 0x70baf5),
            (read, Word::CacheRead, Word::Read, MINT),
            (write, Word::CacheWrite, Word::Write, 0xb394f4),
            (output, Word::Output, Word::Output, 0xf4a073),
            (unknown, Word::Unknown, Word::Other, NEUTRAL),
        ];
        let kinds: Vec<_> = kinds.into_iter().filter(|kind| kind.0 > 0).collect();
        let strip: Vec<_> = kinds.iter().map(|kind| (kind.0, Some(kind.3))).collect();
        let prompt = input as f64 + read as f64 + write as f64;
        let hit = (prompt > 0.0).then(|| read as f64 / prompt).map(|hit| {
            // Nearly all is not all.
            let share = match hit {
                0.9995..1.0 => ">99.9%".to_owned(),
                0.995..1.0 => self.language.decimal(format!("{:.1}%", hit * 100.0)),
                _ => format!("{}%", (hit * 100.0).round()),
            };
            self.muted(self.say(Word::CacheHit))
                .and(&format!(" {share}"), Style::PLAIN)
        });
        let legend = |short: bool, gap| {
            let mut line = Line::default();
            for (index, (tokens, long, brief, color)) in kinds.iter().enumerate() {
                let name = self.say(if short { *brief } else { *long });
                line = line
                    .space(if index > 0 { gap } else { 0 })
                    .then(self.swatch(Some(*color)))
                    .then(self.muted(&format!("{name} ")))
                    .and(&self.compact(*tokens), Style::PLAIN);
            }
            line
        };
        let hit = hit.unwrap_or_default();
        let whole = |line: &Line| line.width() + 2 + hit.width() <= width;
        let mut names = legend(false, 2);
        if !whole(&names) {
            names = legend(true, 2);
        }
        let end = if whole(&names) { hit } else { Line::default() };
        if names.width() > width {
            names = legend(true, 1);
        }
        [self.strip(&strip, width), names.beside(end, width)]
    }

    /// A ranking whose figures line up with those of its neighbor.
    pub(super) fn ranks(
        &self,
        title: Word,
        items: &[Share],
        total: u64,
        width: usize,
        count: usize,
    ) -> Vec<Line> {
        let shown = &items[..count.min(items.len())];
        let mut body: Vec<_> = shown
            .iter()
            .map(|item| {
                let room = width.saturating_sub(19);
                // The family says more than the maker when both don't fit.
                let brief = item.label.strip_prefix("Claude ").filter(|rest| {
                    cells(&item.label) > room
                        && ["Sonnet", "Opus", "Haiku"]
                            .iter()
                            .any(|family| rest.starts_with(family))
                });
                let end = plain(&right(&self.compact(item.tokens), 7))
                    .then(self.muted(&right(&percent(item.tokens, total), 5)));
                self.swatch(item.color)
                    .and(&middle(brief.unwrap_or(&item.label), room), Style::PLAIN)
                    .beside(end, width.saturating_sub(4))
            })
            .collect();
        if shown.is_empty() {
            body.push(self.muted("—"));
        }
        body.resize(count.max(1), Line::default());
        let hint = match shown.len() {
            0 => String::new(),
            count => Word::TopCount.with(self.language, &count.to_string()),
        };
        self.panel(self.heading(self.say(title), false), &hint, width, body)
    }

    /// The last 30 days, or 12 months, in `height` rows of its own and an axis.
    pub(super) fn trend(
        &self,
        trend: &Trend,
        tab: usize,
        width: usize,
        height: usize,
    ) -> Vec<Line> {
        let months = tab == 2;
        let values: &[u64] = if months { &trend.months } else { &trend.days };
        let average = values.iter().map(|&value| u128::from(value)).sum::<u128>()
            / values.len().max(1) as u128;
        let average = self.compact(u64::try_from(average).unwrap_or(u64::MAX));
        let per = if months {
            Word::AverageMonth
        } else {
            Word::AverageDay
        };
        let peak = self.compact(values.iter().copied().max().unwrap_or(0));
        let hint = format!(
            "{}    {}",
            per.with(self.language, &average),
            Word::Peak.with(self.language, &peak)
        );
        let title = self.say(if months {
            Word::Last12Months
        } else {
            Word::Last30Days
        });
        let title = Line::new(title, Style::ink(0x9dd8cb).bold());
        let mut lines = vec![Line::default(), title.beside(self.muted(&hint), width)];
        lines.extend(self.chart(values, height.saturating_sub(1), width));
        let label = |ago: usize| {
            let text = match (months, ago) {
                (true, 0) => self.say(Word::ThisMonth).to_owned(),
                (false, 0) => self.say(Word::Today).to_owned(),
                (true, _) => {
                    let month = trend.end.checked_sub_months(Months::new(ago as u32));
                    self.language.short_month(month.unwrap_or(trend.end))
                }
                (false, _) => {
                    let day = trend.end - chrono::Days::new(ago as u64);
                    self.language.named_date(day, day)
                }
            };
            self.muted(&text)
        };
        let last = values.len().saturating_sub(1);
        let axis = |ticks: usize| {
            (0..ticks)
                .map(|tick| label((last * (ticks - 1 - tick) * 2 + ticks - 1) / (2 * (ticks - 1))))
                .collect::<Vec<_>>()
        };
        lines.push(spread(axis(if width >= 78 { 5 } else { 3 }), width));
        lines
    }

    fn chart(&self, values: &[u64], height: usize, width: usize) -> Vec<Line> {
        const DOTS: [[u32; 4]; 2] = [[1, 2, 4, 64], [8, 16, 32, 128]];
        const SHADES: [u32; 8] = [
            0x9fead4, 0x7cdece, 0x65c8cf, 0x5bb0cc, 0x5198c4, 0x4b80b2, 0x466c99, 0x405c82,
        ];
        if width < 2 || height == 0 || values.len() < 2 {
            return Vec::new();
        }
        // A Braille character has two columns of four dots, and a block two halves.
        let (across, down) = if self.simple { (1, 2) } else { (2, 4) };
        let spans = plot(values, width * across, height * down, self.outline);
        let mut grid = vec![vec![0_u32; width]; height];
        for (x, (from, to)) in spans.into_iter().enumerate() {
            for y in from..to {
                grid[y / down][x / across] |= if self.simple {
                    1 << (y % 2)
                } else {
                    DOTS[x % 2][y % 4]
                };
            }
        }
        let glyph = |cell: u32| match (cell, self.simple) {
            (0, _) => ' ',
            (cell, false) => char::from_u32(0x2800 + cell).unwrap_or(' '),
            (1, true) => '▀',
            (2, true) => '▄',
            (_, true) => '█',
        };
        grid.iter()
            .enumerate()
            .map(|(y, row)| {
                let line: String = row.iter().map(|&cell| glyph(cell)).collect();
                let at = line.char_indices().next_back().map_or(0, |(at, _)| at);
                let shade = SHADES[(y * 7 + (height - 1).max(1) / 2) / (height - 1).max(1)];
                let style = if self.outline {
                    Style::ink(0x8bd6d7)
                } else {
                    Style {
                        dim: !self.colors.rich(),
                        ..Style::ink(shade)
                    }
                };
                // The last column is the period that still grows.
                Line::new(&line[..at], style).and(&line[at..], Style::ink(MINT))
            })
            .collect()
    }

    /// The name, the views or the role, the periods and one status. They give up detail in turn.
    pub(super) fn header(&self, width: usize, top: &Header) -> Line {
        let view = |brief: bool| {
            let mut line = Line::default();
            match top.views {
                None => line = self.muted(top.role),
                Some(active) => {
                    let device = if brief { Word::Local } else { Word::ThisDevice };
                    for (index, word) in [Word::Hub, device].into_iter().enumerate() {
                        line = line.then(self.tab(self.say(word), index == active));
                    }
                }
            }
            line
        };
        let periods = |all: bool| {
            let mut line = Line::default();
            let words = [Word::Today, Word::Month, Word::Total];
            for (index, word) in words.into_iter().enumerate() {
                let active = top.tab == Some(index);
                if top.tab.is_none() || !all && !active {
                    continue;
                }
                let style = if active {
                    Style {
                        underline: all,
                        ..Style::BOLD
                    }
                } else {
                    self.secondary()
                };
                line = line
                    .space(if index > 0 && all { 2 } else { 0 })
                    .and(self.say(word), style);
            }
            line
        };
        let make = |name: &str, brief, all, status: &Line| {
            let left = bold(name).space(2).then(view(brief));
            (left, periods(all), status.clone())
        };
        let full = "Σ Token Monitor";
        let tries = [
            make(full, false, true, &top.status),
            make(full, false, true, &top.short),
            make(full, false, false, &top.status),
            make(full, false, false, &top.short),
            make("Σ", false, false, &top.short),
            make("Σ", true, false, &top.short),
        ];
        let size = |(left, middle, end): &(Line, Line, Line)| {
            let middle = middle.width();
            left.width() + middle + end.width() + if middle > 0 { 4 } else { 2 }
        };
        let fits = tries.iter().position(|parts| size(parts) <= width);
        let [.., last] = &tries;
        let (left, middle, end) = fits.map_or(last, |index| &tries[index]).clone();
        let free = width.saturating_sub(left.width() + middle.width());
        let end = if end.width() + 1 > free {
            end.fill(free.saturating_sub(1))
        } else {
            end
        };
        let gap = (free - end.width()) / 2;
        left.space(gap).then(middle).beside(end, width)
    }

    /// The state on the left and the keys on the right. `q` always has its room.
    pub(super) fn footer(&self, width: usize, left: Line, keys: &[(&str, &str)]) -> Line {
        let hint = |key: &str, action: &str| {
            let action = self.muted(&action.to_lowercase());
            plain(key).space(1).then(action)
        };
        let mut hints = hint("q", self.say(Word::Quit));
        for (key, action) in keys {
            let next = hint(key, action).space(3).then(hints.clone());
            if next.width() + 8 > width {
                break;
            }
            hints = next;
        }
        let room = width.saturating_sub(hints.width() + 2);
        left.fill(if room > 5 { room } else { 0 })
            .beside(hints, width)
    }

    pub(super) fn events(&self, events: &[Event], count: usize, wide: bool) -> Vec<Line> {
        let mut lines: Vec<_> = events
            .iter()
            .take(count)
            .enumerate()
            .map(|(index, event)| {
                let time = if wide {
                    event.time.as_str()
                } else {
                    event.time.get(..5).unwrap_or_default()
                };
                let mark = match event.color {
                    Some(rgb) => Style::ink(rgb),
                    None => self.secondary(),
                };
                let text = match (event.mark, index) {
                    ("!", _) => mark,
                    (_, 0) => Style::PLAIN,
                    _ => self.secondary(),
                };
                self.muted(&format!("{time}  "))
                    .and(&format!("{} ", event.mark), mark)
                    .and(&event.text, text)
            })
            .collect();
        lines.resize(count, Line::default());
        lines
    }
}

pub(super) struct Header<'a> {
    pub(super) role: &'a str,
    /// Which of two views is shown, if there are two.
    pub(super) views: Option<usize>,
    pub(super) tab: Option<usize>,
    pub(super) status: Line,
    pub(super) short: Line,
}

/// Something that happened, newest first in its list.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Event {
    pub(super) time: String,
    pub(super) mark: &'static str,
    pub(super) color: Option<u32>,
    pub(super) text: String,
}

/// Two boxes side by side.
pub(super) fn pair(
    width: usize,
    left: impl FnOnce(usize) -> Vec<Line>,
    end: impl FnOnce(usize) -> Vec<Line>,
) -> Vec<Line> {
    let half = width.saturating_sub(1) / 2;
    let (mut left, mut end) = (left(half), end(width.saturating_sub(half + 1)));
    let rows = left.len().max(end.len());
    left.resize(rows, Line::default());
    end.resize(rows, Line::default());
    let rows = left.into_iter().zip(end);
    rows.map(|(left, end)| left.fill(half).space(1).then(end))
        .collect()
}

/// The parts with the same space between them. The ones in the middle go when there is none.
fn spread(mut parts: Vec<Line>, width: usize) -> Line {
    let length = |parts: &[Line]| parts.iter().map(Line::width).sum::<usize>();
    while parts.len() > 2 && length(&parts) + 2 * (parts.len() - 1) > width {
        parts.remove(parts.len() / 2);
    }
    let gaps = parts.len().saturating_sub(1).max(1);
    let free = width.saturating_sub(length(&parts));
    let mut line = Line::default();
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            let before = free * index / gaps - free * (index - 1) / gaps;
            line = line.space(before.max(1));
        }
        line = line.then(part);
    }
    line.fill(width)
}

/// Which dots each column fills, from the top. The curve stays between its neighbors, so no peak
/// is higher than a real total.
fn plot(values: &[u64], width: usize, height: usize, outline: bool) -> Vec<(usize, usize)> {
    let peak = values.iter().copied().max().unwrap_or(0).max(1) as f64;
    let levels: Vec<_> = values
        .iter()
        .map(|&value| value as f64 / peak * height as f64)
        .collect();
    let last = levels.len() - 1;
    let slopes: Vec<_> = (0..=last)
        .map(|at| {
            if at == 0 {
                return levels[1] - levels[0];
            }
            let before = levels[at] - levels[at - 1];
            if at == last {
                return before;
            }
            let after = levels[at + 1] - levels[at];
            if before * after <= 0.0 {
                0.0
            } else {
                2.0 * before * after / (before + after)
            }
        })
        .collect();
    let mut previous = None;
    (0..width)
        .map(|x| {
            let position = x as f64 * last as f64 / (width - 1) as f64;
            let at = (position as usize).min(last - 1);
            let t = position - at as f64;
            let value = levels[at]
                + (levels[at + 1] - levels[at]) * t * t * (3.0 - 2.0 * t)
                + t * (1.0 - t) * ((1.0 - t) * slopes[at] - t * slopes[at + 1]);
            let top = height - (value.max(0.0).ceil() as usize).min(height);
            let before = previous.replace(top).unwrap_or(top);
            if outline {
                (top.min(before), (top.max(before) + 1).min(height))
            } else {
                (top, height)
            }
        })
        .collect()
}

#[cfg(test)]
pub(super) use tests::LOOK;

#[cfg(test)]
mod tests {
    use super::*;

    pub(in crate::agent) const LOOK: Look = Look {
        colors: Colors::True,
        simple: false,
        framed: true,
        outline: false,
        light: false,
        language: Language::English,
    };

    #[test]
    fn every_color_can_be_read_on_a_light_background() {
        let luminance = |rgb: u32| {
            let [_, red, green, blue] = rgb.to_be_bytes().map(|channel| {
                let channel = f64::from(channel) / 255.0;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * red + 0.7152 * green + 0.0722 * blue
        };
        let contrast = |ink: u32, back: u32| (luminance(back) + 0.05) / (luminance(ink) + 0.05);
        let lines = super::super::agent_view::draw(
            &LOOK,
            &super::super::agent_view::tests::state(),
            0,
            true,
            (104, 44),
        );
        let (mut seen, mut tabs) = (0, 0);
        for line in lines.into_iter().map(on_light) {
            for (text, style) in line.parts() {
                let Some(ink) = style.ink.filter(|_| !text.trim().is_empty()) else {
                    continue;
                };
                // A rule stays behind the data.
                if ink == dark_ink(FAINT) {
                    assert!(contrast(ink, 0xffffff) < 2.0);
                    continue;
                }
                for paper in [0xffffff, 0xfdf6e3] {
                    let back = style.back.unwrap_or(paper);
                    assert!(contrast(ink, back) >= 4.5, "{text} {ink:06x} on {back:06x}");
                }
                seen += 1;
                tabs += usize::from(style.back.is_some());
            }
        }
        assert!(seen > 40 && tabs == 1, "{seen} {tabs}");
        assert!(contrast(dark_ink(MINT), pale_back(ROW_BACK)) >= 4.5);
        // What is dark enough stays as it is.
        assert_eq!(dark_ink(0x123456), 0x123456);
        assert_eq!(dark_ink(0), 0);
    }

    #[test]
    fn counts_and_costs_read_like_those_of_the_app() {
        let portuguese = Look {
            language: Language::Portuguese,
            ..LOOK
        };
        for (count, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            // As the app does, because 1.15 is a little less than that in a computer.
            (1_150, "1.1K"),
            (1_250, "1.3K"),
            (999_949, "999.9K"),
            (999_950, "1M"),
            (12_300_000_000, "12.3B"),
            (5_000_000_000_000, "5T"),
        ] {
            assert_eq!(LOOK.compact(count), text);
            #[cfg(windows)]
            for look in [LOOK, portuguese] {
                let app = crate::desktop_ui::Compact {
                    language: look.language,
                    ..Default::default()
                };
                assert_eq!(look.compact(count).replace(',', "."), app.count(count));
            }
        }
        #[cfg(windows)]
        for count in (1_000..1_100_000)
            .step_by(50)
            .flat_map(|count| [count, count * 1_000])
        {
            let app = crate::desktop_ui::Compact::default();
            assert_eq!(LOOK.compact(count), app.count(count), "{count}");
        }
        assert_eq!(portuguese.compact(1_250), "1,3K");
        assert_eq!(LOOK.cost(Some(1_234.5), 0), "$1,234.50");
        assert_eq!(LOOK.cost(Some(0.0014), 9), "$0.0014 + ?");
        assert_eq!(LOOK.cost(Some(0.0), 0), "$0.00");
        assert_eq!(LOOK.cost(Some(0.0), 9), "—");
        assert_eq!(LOOK.cost(None, 0), "—");
        assert_eq!(percent(1, 1_000), "<1%");
        assert_eq!(percent(1, 0), "100%");
    }

    #[test]
    fn every_part_keeps_its_width() {
        let share = |label: &str, tokens, color| Share {
            id: None,
            label: label.into(),
            tokens,
            color,
        };
        let period = Period {
            total: 1_000_000,
            parts: [300_000, 500_000, 50_000, 100_000, 50_000],
            tools: vec![
                share("コーディング用の生成ツール", 600_000, Some(1)),
                share("Codex", 200_000, None),
                share("Claude", 100_000, None),
                share("Goose", 100_000, Some(2)),
            ],
            ..Period::default()
        };
        let trend = Trend {
            days: std::array::from_fn(|day| (day as u64 * 7_919) % 90_000),
            months: std::array::from_fn(|month| month as u64),
            end: "2026-12-24".parse().unwrap(),
        };
        let header = |views| Header {
            role: "Agent",
            views,
            tab: Some(1),
            status: ink("● 已同步 12:00 · 192.168.100.100", MINT),
            short: ink("● 已同步", MINT),
        };
        for language in Language::CHOICES {
            for (colors, simple, framed, outline) in [
                (Colors::True, false, true, false),
                (Colors::None, false, false, true),
                (Colors::Basic, true, true, true),
            ] {
                let look = Look {
                    colors,
                    simple,
                    framed,
                    outline,
                    light: false,
                    language,
                };
                for width in [28, 34, 40, 60, 77, 118] {
                    let mut lines = look.mix(&period, width).to_vec();
                    lines.extend(look.anatomy(&period, width));
                    lines.extend(look.trend(&trend, 0, width, 6).into_iter().skip(1));
                    lines.extend(look.trend(&trend, 2, width, 6).into_iter().skip(1));
                    lines.push(look.header(width, &header(None)));
                    lines.push(look.header(width, &header(Some(1))));
                    let keys = [("tab", "Hub"), ("← →", "期間")];
                    lines.push(look.footer(width, plain("生成された名前 → hub"), &keys));
                    let ranks = look.ranks(Word::Models, &period.tools, period.total, width, 5);
                    lines.extend(ranks.into_iter().take(6));
                    for line in &lines {
                        assert_eq!(line.width(), width, "{:?}", line.text());
                    }
                }
            }
        }
        assert!(look_footer(40).ends_with("q quit"));
        assert!(look_footer(10).ends_with("q quit"));
    }

    #[test]
    fn a_pair_fits_into_no_room_at_all() {
        for width in 0..4 {
            let widths = std::cell::Cell::new((0, 0));
            let side = |set: fn((usize, usize), usize) -> (usize, usize)| {
                let widths = &widths;
                move |width| {
                    widths.set(set(widths.get(), width));
                    Vec::new()
                }
            };
            let rows = pair(
                width,
                side(|(_, end), width| (width, end)),
                side(|(left, _), width| (left, width)),
            );
            assert!(rows.is_empty());
            let (left, end) = widths.get();
            assert_eq!(left + end, width.saturating_sub(1));
        }
    }

    fn look_footer(width: usize) -> String {
        LOOK.footer(width, plain("generated"), &[("tab", "Hub")])
            .text()
    }

    #[test]
    fn the_chart_never_rises_above_a_real_total() {
        let spans = plot(&[0, 10, 0, 5, 5, 0], 60, 16, false);
        assert_eq!(spans.iter().map(|span| span.0).min(), Some(0));
        assert_eq!(spans[0], (16, 16));
        assert!(spans[36..=48].iter().all(|span| span.0 >= 8));
        let outline = plot(&[0, 10, 0], 20, 16, true);
        assert!(outline.windows(2).all(|pair| pair[0].0 <= pair[1].1));
        let lines = LOOK.chart(&[1, 3, 2], 3, 10);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].text().chars().all(|dots| dots as u32 > 0x2800));
        let simple = Look {
            simple: true,
            ..LOOK
        };
        let lines = simple.chart(&[1, 3, 2], 3, 10);
        assert!(
            lines
                .iter()
                .all(|line| line.text().chars().all(|c| " ▄█".contains(c)))
        );
    }
}
