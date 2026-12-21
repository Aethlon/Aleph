use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    match aethlon_connect::cli::run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
