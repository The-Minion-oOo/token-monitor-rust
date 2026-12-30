//! The text that Linux and macOS have about a process.

/// When a process started, in the clock ticks of `/proc/<pid>/stat`. Nothing once it ended.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(super) fn start_ticks(stat: &str) -> Option<i64> {
    // The name of the program is in brackets and can hold brackets and spaces itself.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let state = fields.next()?;
    // The state is the third field and the start the twenty-second.
    let ticks = fields.nth(18)?.parse().ok()?;
    (!matches!(state, "Z" | "X" | "x")).then_some(ticks)
}

/// The start in what `ps -o stat=,lstart=` prints, as `recorded_start` reads it.
#[cfg(any(target_os = "macos", test))]
pub(super) fn printed_start(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let state = words.next()?;
    let start: Vec<_> = words.collect();
    (!state.starts_with(['Z', 'X', 'x']) && start.len() == 5).then(|| start.join(" "))
}

/// The words of each command line that starts with this program.
pub(super) fn command_lines(list: &str, program: &str) -> Vec<Vec<String>> {
    list.lines()
        .map(|line| line.split_whitespace().map(str::to_owned).collect())
        .filter(|words: &Vec<String>| {
            words
                .first()
                .is_some_and(|word| word.rsplit('/').next() == Some(program))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_process_comes_after_its_name() {
        let stat = |name: &str, state: &str| {
            let zeros = "0 ".repeat(18);
            format!("4242 ({name}) {state} {zeros}987654 0 0\n")
        };
        assert_eq!(start_ticks(&stat("claude", "S")), Some(987_654));
        assert_eq!(start_ticks(&stat("a) R (b", "R")), Some(987_654));
        for ended in ["Z", "X", "x"] {
            assert_eq!(start_ticks(&stat("claude", ended)), None);
        }
        assert_eq!(start_ticks("4242 (claude) S 1 2"), None);
        assert_eq!(start_ticks(""), None);
    }

    #[test]
    fn a_printed_start_needs_its_state_and_a_whole_date() {
        assert_eq!(
            printed_start("Ss+  Tue Dec  1 09:08:07 2026 \n").as_deref(),
            Some("Tue Dec 1 09:08:07 2026")
        );
        assert_eq!(printed_start("Z    Tue Dec  1 09:08:07 2026"), None);
        assert_eq!(printed_start("Ss"), None);
        assert_eq!(printed_start(""), None);
    }

    #[test]
    fn only_the_program_itself_is_listed() {
        let list = "/opt/app/codex exec-server --port 0\n\
                    codex --version\n\
                    grep codex\n\
                    /opt/codex/other codex\n\n";
        assert_eq!(
            command_lines(list, "codex"),
            [
                &["/opt/app/codex", "exec-server", "--port", "0"][..],
                &["codex", "--version"],
            ]
        );
    }
}
