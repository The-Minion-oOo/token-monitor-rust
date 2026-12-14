fn main() -> std::process::ExitCode {
    match token_monitor_rust::run_hub() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Token Monitor Hub: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
