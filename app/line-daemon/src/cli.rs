//! Command line: `line-daemon [--demo] [--demo-scenario NAME]`, parsed by clap. Help and usage
//! errors are Japanese (`strings`), so clap's English built-in flags and messages are replaced.

use std::ffi::OsString;
use std::process::ExitCode;
use std::time::Duration;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, Parser, ValueEnum};
use line_core::{KeyringState, LoginFailure};
use line_service::DemoConfig;

use crate::error::EXIT_USAGE;
use crate::strings;

/// Options of a daemon run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Serve the synthetic `DemoBackend` instead of the LINE engine.
    pub demo: bool,
    /// Which session, keyring and login script the demo starts with.
    pub scenario: DemoScenario,
}

/// Starting points of the demo, so every login and session screen of the GUI can be reached
/// (`--demo-scenario NAME`; clap derives the kebab-case names).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum DemoScenario {
    /// Logged in, keyring ready (`logged-in`).
    #[default]
    LoggedIn,
    /// Logged out; the scripted login succeeds (`logged-out`).
    LoggedOut,
    /// Logged out; the PIN expires (`login-timeout`).
    LoginTimeout,
    /// Logged out; the phone does not allow the login (`login-not-allowed`, QR-login code 3).
    LoginNotAllowed,
    /// Logged out; the server requires a newer client (`login-upgrade`).
    LoginUpgrade,
    /// Logged out; the login fails with a network error (`login-error`).
    LoginError,
    /// No Secret Service provider (`no-keyring`).
    NoKeyring,
    /// The keyring is locked (`locked-keyring`).
    LockedKeyring,
    /// Logged in, then signed out by another PC client after [`DemoScenario::KICK_AFTER`]
    /// (`kicked`).
    Kicked,
}

impl DemoScenario {
    /// How long the `kicked` scenario's sessions last.
    pub const KICK_AFTER: Duration = Duration::from_secs(20);

    /// Adjusts the default demo configuration to this scenario.
    pub fn configure(self, config: &mut DemoConfig) {
        let logged_out = !matches!(self, DemoScenario::LoggedIn | DemoScenario::Kicked);
        config.start_logged_in = !logged_out;
        config.login_failure = match self {
            DemoScenario::LoginTimeout => Some(LoginFailure::Timeout),
            DemoScenario::LoginNotAllowed => Some(LoginFailure::QrRejected { code: 3 }),
            DemoScenario::LoginUpgrade => Some(LoginFailure::UpgradeRequired),
            DemoScenario::LoginError => Some(LoginFailure::Network),
            _ => None,
        };
        config.keyring = match self {
            DemoScenario::NoKeyring => KeyringState::NoSecretService,
            DemoScenario::LockedKeyring => KeyringState::NeedsUnlock,
            _ => KeyringState::Ready,
        };
        config.kick_after = (self == DemoScenario::Kicked).then_some(Self::KICK_AFTER);
    }
}

/// The clap definition. The help and version flags are declared here because clap's built-in
/// ones have English help text.
#[derive(Debug, Parser)]
#[command(
    name = "line-daemon",
    version,
    about = strings::ABOUT,
    override_usage = strings::USAGE,
    help_template = strings::HELP_TEMPLATE,
    disable_help_flag = true,
    disable_version_flag = true,
    args_override_self = true
)]
struct Args {
    #[arg(long, help = strings::HELP_DEMO)]
    demo: bool,
    #[arg(
        long,
        value_enum,
        value_name = strings::SCENARIO_VALUE,
        hide_possible_values = true,
        help = strings::HELP_DEMO_SCENARIO
    )]
    demo_scenario: Option<DemoScenario>,
    #[arg(short, long, action = ArgAction::Help, help = strings::HELP_HELP)]
    help: Option<bool>,
    #[arg(short = 'V', long, action = ArgAction::Version, help = strings::HELP_VERSION)]
    version: Option<bool>,
}

impl From<Args> for Options {
    /// `--demo-scenario` implies `--demo`.
    fn from(args: Args) -> Self {
        Options {
            demo: args.demo || args.demo_scenario.is_some(),
            scenario: args.demo_scenario.unwrap_or_default(),
        }
    }
}

/// Parses the command line, program name first. `--help` and `--version` come back as errors
/// of kind `DisplayHelp` and `DisplayVersion`; pass every error to [`report`].
pub fn parse(
    args: impl IntoIterator<Item = impl Into<OsString> + Clone>,
) -> Result<Options, clap::Error> {
    Args::try_parse_from(args).map(Options::from)
}

/// Prints the help or version on stdout, or a Japanese usage error on stderr, and returns the
/// exit code (`EXIT_USAGE` for usage errors).
pub fn report(error: &clap::Error) -> ExitCode {
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => match error.print() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        _ => {
            eprintln!("{}\n{}", usage_error(error), strings::SEE_HELP);
            ExitCode::from(EXIT_USAGE)
        }
    }
}

/// The Japanese message for a usage error, naming the offending argument or value.
fn usage_error(error: &clap::Error) -> String {
    let context = |kind| match error.get(kind) {
        Some(ContextValue::String(value)) => Some(value.as_str()),
        _ => None,
    };
    let argument = context(ContextKind::InvalidArg);
    match (error.kind(), argument, context(ContextKind::InvalidValue)) {
        (ErrorKind::UnknownArgument, Some(argument), _) => {
            format!("{} {argument}", strings::UNKNOWN_ARGUMENT)
        }
        (_, Some(argument), Some("")) => format!("{} {argument}", strings::MISSING_VALUE),
        (_, Some(argument), Some(value)) => {
            format!("{} {value}（{argument}）", strings::INVALID_VALUE)
        }
        _ => strings::INVALID_ARGUMENTS.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Options, clap::Error> {
        parse(std::iter::once("line-daemon").chain(args.iter().copied()))
    }

    fn run(demo: bool, scenario: DemoScenario) -> Options {
        Options { demo, scenario }
    }

    fn error(args: &[&str]) -> (ErrorKind, String) {
        let error = parse_strs(args).unwrap_err();
        (error.kind(), usage_error(&error))
    }

    #[test]
    fn command_is_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn parses_flags() {
        assert_eq!(parse_strs(&[]).unwrap(), run(false, DemoScenario::LoggedIn));
        assert_eq!(
            parse_strs(&["--demo"]).unwrap(),
            run(true, DemoScenario::LoggedIn)
        );
        assert_eq!(error(&["--demo", "--help"]).0, ErrorKind::DisplayHelp);
        assert_eq!(error(&["-V"]).0, ErrorKind::DisplayVersion);
        assert_eq!(
            error(&["--demo", "--spawned"]),
            (
                ErrorKind::UnknownArgument,
                format!("{} --spawned", strings::UNKNOWN_ARGUMENT)
            )
        );
        assert_eq!(
            error(&["--demo=yes"]).1,
            format!("{} yes（--demo）", strings::INVALID_VALUE)
        );
    }

    #[test]
    fn parses_demo_scenarios() {
        assert_eq!(
            parse_strs(&["--demo-scenario", "kicked"]).unwrap(),
            run(true, DemoScenario::Kicked)
        );
        assert_eq!(
            parse_strs(&["--demo", "--demo-scenario=login-timeout"]).unwrap(),
            run(true, DemoScenario::LoginTimeout)
        );
        assert_eq!(
            parse_strs(&["--demo-scenario=kicked", "--demo-scenario", "no-keyring"]).unwrap(),
            run(true, DemoScenario::NoKeyring)
        );
        let argument = format!("--demo-scenario <{}>", strings::SCENARIO_VALUE);
        assert_eq!(
            error(&["--demo-scenario=nope"]).1,
            format!("{} nope（{argument}）", strings::INVALID_VALUE)
        );
        assert_eq!(
            error(&["--demo-scenario"]).1,
            format!("{} {argument}", strings::MISSING_VALUE)
        );
    }

    #[test]
    fn help_lists_every_scenario() {
        let help = Args::command().render_help().to_string();
        for scenario in DemoScenario::value_variants() {
            let name = scenario.to_possible_value().unwrap();
            assert!(
                help.contains(name.get_name()),
                "{} in --help",
                name.get_name()
            );
        }
    }

    #[test]
    fn scenarios_configure_the_demo() {
        let configured = |scenario: DemoScenario| {
            let mut config = DemoConfig::new(1, "/nonexistent");
            scenario.configure(&mut config);
            config
        };
        let default = configured(DemoScenario::LoggedIn);
        assert_eq!(default, DemoConfig::new(1, "/nonexistent"));
        let locked = configured(DemoScenario::LockedKeyring);
        assert_eq!(
            (locked.start_logged_in, locked.keyring),
            (false, KeyringState::NeedsUnlock)
        );
        let not_allowed = configured(DemoScenario::LoginNotAllowed);
        assert_eq!(
            not_allowed.login_failure,
            Some(LoginFailure::QrRejected { code: 3 })
        );
        let kicked = configured(DemoScenario::Kicked);
        assert!(kicked.start_logged_in);
        assert_eq!(kicked.kick_after, Some(DemoScenario::KICK_AFTER));
    }
}
