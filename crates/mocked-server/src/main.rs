//! `mocked-server` binary for manual runs: serves the fake LEGY on a fixed address and writes
//! the test CA to a file the client can be pointed at.
//!
//! ```text
//! mocked-server [--listen 127.0.0.1:8443] [--ca-out mocked-server-ca.pem]
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use line_protocol::endpoint::Endpoint;
use line_protocol::idl::talk_service::GetProfileArgs;
use line_protocol::thrift::Reply;
use mocked_server::{HeaderRules, MockServer, ThriftService, fixtures, services};

/// Serves the fake LEGY and writes its test CA to a file.
#[derive(Debug, Parser)]
#[command(version)]
struct Args {
    /// Address to listen on.
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:8443")]
    listen: SocketAddr,
    /// Where to write the test CA (PEM).
    #[arg(long, value_name = "PATH", default_value = "mocked-server-ca.pem")]
    ca_out: PathBuf,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("mocked_server=debug")),
        )
        .init();

    let server = match MockServer::builder()
        .listen(args.listen)
        .endpoint(
            Endpoint::Talk,
            ThriftService::new()
                .headers(HeaderRules::AUTHENTICATED)
                .void_method("noop")
                .method::<GetProfileArgs, _, _>(|_, _| async {
                    Reply::Success(fixtures::profile(1))
                }),
        )
        .endpoint(Endpoint::TokenRefresh, services::token_refresh())
        .endpoint(Endpoint::Shop, services::shop())
        .start()
        .await
    {
        Ok(server) => server,
        Err(err) => {
            eprintln!("mocked-server: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = std::fs::write(&args.ca_out, server.ca_pem()) {
        eprintln!("mocked-server: writing {}: {err}", args.ca_out.display());
        return ExitCode::FAILURE;
    }
    let tokens = server.tokens().issue();
    println!("listening on {}", server.base_url());
    println!("test CA written to {}", args.ca_out.display());
    // Synthetic values from mocked_server::fixtures, safe to print.
    println!("access token: {}", tokens.access);
    println!("refresh token: {}", tokens.refresh);

    match tokio::signal::ctrl_c().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("mocked-server: waiting for Ctrl-C: {err}");
            ExitCode::FAILURE
        }
    }
}
