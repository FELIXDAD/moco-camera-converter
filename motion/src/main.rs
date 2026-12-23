use std::process::ExitCode;

fn main() -> ExitCode {
    match moco_preview::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
