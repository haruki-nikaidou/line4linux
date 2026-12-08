//! Command line: `line-daemon [--demo]`.

use std::ffi::OsString;
use std::fmt;

/// What the command line asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Run the daemon.
    Run(Options),
    /// Print the usage and exit.
    Help,
    /// Print the version and exit.
    Version,
}

/// Options of a daemon run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Serve the synthetic `DemoBackend` instead of the LINE engine.
    pub demo: bool,
}

/// An argument the daemon does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError {
    /// The argument.
    pub argument: OsString,
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown argument {:?}", self.argument)
    }
}

impl std::error::Error for UsageError {}

/// Parses the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, UsageError> {
    let mut options = Options::default();
    for argument in args {
        match argument.to_str() {
            Some("--demo") => options.demo = true,
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            _ => return Err(UsageError { argument }),
        }
    }
    Ok(Command::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_flags() {
        assert_eq!(parse_strs(&[]), Ok(Command::Run(Options { demo: false })));
        assert_eq!(
            parse_strs(&["--demo"]),
            Ok(Command::Run(Options { demo: true }))
        );
        assert_eq!(parse_strs(&["--demo", "--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["-V"]), Ok(Command::Version));
        assert_eq!(
            parse_strs(&["--demo", "--spawned"]),
            Err(UsageError {
                argument: "--spawned".into()
            })
        );
    }
}
