fn main() -> std::process::ExitCode {
    match token_monitor_rust::run_agent() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Token Monitor Agent: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
