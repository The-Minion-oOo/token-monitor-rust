//! A choice with the arrow keys, below the last line of the terminal.

use super::screen::cells;
use super::term::{self, Input, Key};
use std::io;

/// What is before each name.
const MARGIN: usize = 7;

/// Returns the chosen one, or nothing when this terminal can't show the choices.
pub(super) fn pick(choices: &[&str], current: usize) -> io::Result<Option<usize>> {
    let (columns, rows) = term::size();
    let fits = choices.len() + 1 < rows
        && choices
            .iter()
            .all(|choice| cells(choice) + MARGIN < columns);
    // An old console knows no escape sequences.
    let Some(_raw) = fits.then(term::Raw::lines).and_then(Result::ok) else {
        return Ok(None);
    };
    let color = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let mut at = current;
    // Without Enter nothing is chosen.
    let mut end = Some(io::ErrorKind::UnexpectedEof);
    term::print(&list(choices, at, color))?;
    let up = format!("\x1b[{}A\r", choices.len() + 1);
    term::read(false, |input| {
        match input {
            Input::Key(Key::Enter) => end = None,
            Input::Key(Key::Interrupt) => end = Some(io::ErrorKind::Interrupted),
            Input::Key(key) => at = moved(key, at, choices.len()),
            _ => (),
        }
        let more = end == Some(io::ErrorKind::UnexpectedEof);
        // Reading ends with the terminal, if it can't show this.
        more && term::print(&format!("{up}{}", list(choices, at, color))).is_ok()
    })?;
    if let Some(kind) = end {
        return Err(kind.into());
    }
    let chosen = term::printable(choices[at]);
    term::print(&format!("{up}\x1b[J  {}  {chosen}\r\n", at + 1))?;
    Ok(Some(at))
}

/// The selection after a key. It goes around, and a number goes straight to its choice.
fn moved(key: Key, at: usize, count: usize) -> usize {
    match key {
        Key::Up | Key::Left => at.checked_sub(1).unwrap_or(count - 1),
        Key::Down | Key::Right | Key::Tab => (at + 1) % count,
        Key::Char(number) => number
            .to_digit(10)
            .and_then(|number| (number as usize).checked_sub(1))
            .filter(|&choice| choice < count)
            .unwrap_or(at),
        _ => at,
    }
}

fn list(choices: &[&str], at: usize, color: bool) -> String {
    let mut lines = String::new();
    for (index, choice) in choices.iter().enumerate() {
        let line = format!("{}  {}", index + 1, term::printable(choice));
        lines += &match (index == at, color) {
            (true, true) => format!("  \x1b[1;36m> {line}\x1b[0m"),
            (true, false) => format!("  \x1b[1m> {line}\x1b[0m"),
            (false, _) => format!("    {line}"),
        };
        lines += "\x1b[K\r\n";
    }
    lines + "    \x1b[2m↑ ↓  Enter\x1b[0m\x1b[K\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_go_around_and_a_number_goes_to_its_choice() {
        for (key, at, next) in [
            (Key::Down, 0, 1),
            (Key::Down, 2, 0),
            (Key::Up, 0, 2),
            (Key::Up, 2, 1),
            (Key::Char('3'), 0, 2),
            (Key::Char('0'), 1, 1),
            (Key::Char('4'), 1, 1),
            (Key::Char('x'), 1, 1),
            (Key::Backspace, 1, 1),
        ] {
            assert_eq!(moved(key, at, 3), next, "{key:?} {at}");
        }
    }

    #[test]
    fn the_selection_shows_without_color_too() {
        let shown = list(&["Agent", "Hub\x1b[2J"], 1, false);
        assert!(shown.contains("    1  Agent\x1b[K\r\n"));
        assert!(shown.contains("\x1b[1m> 2  Hub[2J\x1b[0m"));
        assert!(!shown.contains("\x1b[2J") && !shown.contains("36m"));
        let widest = "  > 1  ";
        assert_eq!(cells(widest), MARGIN);
    }
}
