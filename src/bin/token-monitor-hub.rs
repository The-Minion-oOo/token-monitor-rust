fn main() -> std::process::ExitCode {
    match token_monitor_rust::run_hub() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            token_monitor_rust::warn(format_args!("Token Monitor Hub: {error}"));
            std::process::ExitCode::FAILURE
        }
    }
}
