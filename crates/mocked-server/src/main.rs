//! `mocked-server` binary for manual runs: serves the fake LEGY on a fixed address and writes
//! the test CA to a file the client can be pointed at.
//!
//! ```text
//! mocked-server [--listen 127.0.0.1:8443] [--ca-out mocked-server-ca.pem]
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use line_protocol::endpoint::Endpoint;
use line_protocol::idl::talk_service::GetProfileArgs;
use line_protocol::thrift::Reply;
use mocked_server::{HeaderRules, MockServer, ThriftService, fixtures};

const USAGE: &str = "usage: mocked-server [--listen ADDR] [--ca-out PATH]";

struct Args {
    listen: SocketAddr,
    ca_out: PathBuf,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        listen: SocketAddr::from(([127, 0, 0, 1], 8443)),
        ca_out: PathBuf::from("mocked-server-ca.pem"),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag.as_str() {
            "--listen" => {
                args.listen = value()?
                    .parse()
                    .map_err(|e| format!("--listen: {e}\n{USAGE}"))?;
            }
            "--ca-out" => args.ca_out = PathBuf::from(value()?),
            "-h" | "--help" => return Err(USAGE.to_owned()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("mocked_server=debug")),
        )
        .init();
    let args = match parse_args() {
        Ok(args) => args,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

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
