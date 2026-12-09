//! `line-daemon`: the line4linux background service (see the library docs).

use std::process::ExitCode;

use anyhow::Context;
use line_daemon::{BUILD, Command, EXIT_USAGE, StartError, cli, logging, strings};

fn main() -> ExitCode {
    let options = match cli::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run(options)) => options,
        Ok(Command::Help) => {
            println!("{}", strings::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("{BUILD}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!(
                "{} {}\n{}",
                strings::UNKNOWN_ARGUMENT,
                error.argument.to_string_lossy(),
                strings::SEE_HELP
            );
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let log = match logging::init() {
        Ok(log) => log,
        Err(error) => {
            eprintln!("{} {error:#}", strings::FAILED);
            return ExitCode::FAILURE;
        }
    };
    tracing::info!(
        build = BUILD,
        demo = options.demo,
        scenario = ?options.scenario,
        logs = ?log.target(),
        "starting"
    );

    let result = tokio::runtime::Runtime::new()
        .context("starting the tokio runtime")
        .and_then(|runtime| runtime.block_on(line_daemon::run(options)));
    // The runtime is gone here; `log` is dropped last and flushes the log file.
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "line-daemon failed");
            match error.downcast_ref::<StartError>() {
                Some(start) => {
                    eprintln!("{}\n({start})", start.user_message());
                    ExitCode::from(start.exit_code())
                }
                None => {
                    eprintln!("{} {error:#}", strings::FAILED);
                    ExitCode::FAILURE
                }
            }
        }
    }
}
