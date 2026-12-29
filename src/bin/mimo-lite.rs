use std::process::ExitCode;

fn main() -> ExitCode {
    match mimo::lite::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("MimoTrip · {message}");
            ExitCode::FAILURE
        }
    }
}
