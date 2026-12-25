//! What the console programs write. `println!` and `eprintln!` panic when nobody reads any more.

use std::fmt::{self, Display};
use std::io::{self, Write};

/// The reader of the output has gone, as after `| head`. That is no failure of the program.
#[derive(Debug)]
struct Unread;

impl Display for Unread {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Nothing reads the output any more.")
    }
}

impl std::error::Error for Unread {}

/// Writes a line. Only a reader that has gone is an error, which ends a command that has nothing
/// else to do. A full disk under a log doesn't stop the program.
pub(crate) fn say(line: impl Display) -> io::Result<()> {
    written(writeln!(io::stdout().lock(), "{line}"))
}

fn written(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, Unread))
        }
        _ => Ok(()),
    }
}

/// Writes a line of a program that goes on, whether anyone reads it or not.
pub(crate) fn log(line: impl Display) {
    let _ = say(line);
}

/// Writes a line about a problem, if anyone reads it.
pub fn warn(line: impl Display) {
    let _ = writeln!(io::stderr().lock(), "{line}");
}

/// Ends a program normally when only its reader has gone.
pub(crate) fn finish(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.get_ref().is_some_and(|source| source.is::<Unread>()) => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_reader_that_has_gone_ends_a_program_and_does_so_normally() {
        let failed = |kind: io::ErrorKind| Err(kind.into());
        let gone = written(failed(io::ErrorKind::BrokenPipe));
        assert!(gone.is_err() && finish(gone).is_ok());
        assert!(written(failed(io::ErrorKind::StorageFull)).is_ok());
        // The same error from a connection is still one.
        assert!(finish(failed(io::ErrorKind::BrokenPipe)).is_err());
    }
}
