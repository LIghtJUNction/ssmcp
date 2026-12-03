use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match ssmcp_forward::daemon::run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ssmcpd: {error}");
            ExitCode::FAILURE
        }
    }
}
