use std::fs::File;
use std::io::{self, Write};
use std::process::ExitCode;

fn report() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next().filter(|_| args.next().is_none()) else {
        return Err(io::Error::other(
            "Pass a format 2 plugin package path or - for standard input.",
        ));
    };
    let report = if path == "-" {
        token_monitor_rust::plugin_package::inspect(io::stdin().lock())?
    } else {
        token_monitor_rust::plugin_package::inspect(File::open(path)?)?
    };
    let mut output = io::stdout().lock();
    serde_json::to_writer_pretty(&mut output, &report)?;
    writeln!(output)
}

fn main() -> ExitCode {
    match report() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Plugin package: {error}");
            ExitCode::FAILURE
        }
    }
}
