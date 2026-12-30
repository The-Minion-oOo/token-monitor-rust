//! The parts of ChatGPT that run tasks on this computer. Each is a `codex exec-server` process,
//! whose command line names the environment that the server knows it by. A folder alone proves
//! nothing, because another computer can have the same one.

use crate::platform::command_lines;
use std::collections::BTreeSet;

/// The environments that run here, or `None` when the processes can't be listed.
pub(super) fn environments() -> Option<BTreeSet<String>> {
    let lines = command_lines("codex")?;
    Some(lines.iter().filter_map(|line| environment(line)).collect())
}

/// The environment of `codex [-c name=value | --enable name]... exec-server --environment-id <id>`. Any other
/// command can hold these words as an argument.
fn environment(words: &[String]) -> Option<String> {
    let mut words = words.iter().map(String::as_str);
    let program = words.next()?.rsplit(['\\', '/']).next()?;
    if !["codex", "codex.exe"]
        .iter()
        .any(|name| program.eq_ignore_ascii_case(name))
    {
        return None;
    }
    loop {
        match words.next()? {
            "-c" | "--config" => _ = words.next()?.split_once('=')?,
            "--enable" | "--disable" => {
                let name = words.next()?.as_bytes();
                let plain = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
                let part = |byte: &u8| plain(byte) || b".-".contains(byte);
                if !name.first().is_some_and(plain) || !name.iter().all(part) {
                    return None;
                }
            }
            "exec-server" => break,
            _ => return None,
        }
    }
    words.find(|&word| word == "--environment-id")?;
    let id = words.next()?;
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
    (!id.is_empty() && id.bytes().all(valid)).then(|| id.to_owned())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::platform::split_command;

    #[test]
    fn only_a_process_that_runs_tasks_names_its_environment() {
        let read = |line| environment(&split_command(line));
        for line in [
            "codex exec-server --environment-id env_1-a",
            r#""C:\Program Files\ChatGPT\codex.exe" exec-server --port 0 --environment-id "env_1-a""#,
            r#"C:\apps\Codex.EXE -c forced_login_method=\"chatgpt\" --config "a.b=c d" exec-server --environment-id env_1-a --more"#,
            "codex --enable remote_a -c a=b --disable old.b exec-server --environment-id env_1-a",
        ] {
            assert_eq!(read(line).as_deref(), Some("env_1-a"), "{line}");
        }
        for line in [
            "codex exec-server",
            "codex exec-server --environment-id",
            "codex exec-server --environment-id a/b",
            "codex exec codex exec-server --environment-id env_1-a",
            "codex -c exec-server --environment-id env_1-a",
            "codex --enable exec-server --environment-id env_1-a",
            "codex --enable --yes exec-server --environment-id env_1-a",
            "cmd /c codex exec-server --environment-id env_1-a",
            r"C:\codex.exe\other.exe exec-server --environment-id env_1-a",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
    }
}
