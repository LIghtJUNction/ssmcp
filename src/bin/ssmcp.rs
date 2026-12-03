use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match ssmcp_forward::client::run().await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ssmcp: {error}");
            ExitCode::FAILURE
        }
    }
}
