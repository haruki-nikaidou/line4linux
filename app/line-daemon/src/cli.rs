//! Command line: `line-daemon [--demo] [--demo-scenario NAME]`.

use std::ffi::OsString;
use std::fmt;
use std::time::Duration;

use line_core::{KeyringState, LoginFailure};
use line_service::DemoConfig;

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
    /// Which session, keyring and login script the demo starts with.
    pub scenario: DemoScenario,
}

/// Starting points of the demo, so every login and session screen of the GUI can be reached
/// (`--demo-scenario NAME`; the names are listed in `strings::USAGE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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

    /// Every scenario with its command-line name.
    pub const ALL: [(&'static str, DemoScenario); 9] = [
        ("logged-in", DemoScenario::LoggedIn),
        ("logged-out", DemoScenario::LoggedOut),
        ("login-timeout", DemoScenario::LoginTimeout),
        ("login-not-allowed", DemoScenario::LoginNotAllowed),
        ("login-upgrade", DemoScenario::LoginUpgrade),
        ("login-error", DemoScenario::LoginError),
        ("no-keyring", DemoScenario::NoKeyring),
        ("locked-keyring", DemoScenario::LockedKeyring),
        ("kicked", DemoScenario::Kicked),
    ];

    /// The scenario called `name` on the command line.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, scenario)| *scenario)
    }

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

/// The `--demo-scenario` option.
const SCENARIO: &str = "--demo-scenario";

/// Parses the arguments after the program name. `--demo-scenario NAME` (or
/// `--demo-scenario=NAME`) implies `--demo`.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, UsageError> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        let name = match argument.to_str() {
            Some("--demo") => {
                options.demo = true;
                continue;
            }
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some(SCENARIO) => args.next().ok_or(UsageError {
                argument: argument.clone(),
            })?,
            Some(other) => match other
                .strip_prefix(SCENARIO)
                .and_then(|v| v.strip_prefix('='))
            {
                Some(name) => OsString::from(name),
                None => return Err(UsageError { argument }),
            },
            None => return Err(UsageError { argument }),
        };
        options.scenario = name
            .to_str()
            .and_then(DemoScenario::from_name)
            .ok_or(UsageError { argument: name })?;
        options.demo = true;
    }
    Ok(Command::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from))
    }

    fn run(demo: bool, scenario: DemoScenario) -> Result<Command, UsageError> {
        Ok(Command::Run(Options { demo, scenario }))
    }

    #[test]
    fn parses_flags() {
        assert_eq!(parse_strs(&[]), run(false, DemoScenario::LoggedIn));
        assert_eq!(parse_strs(&["--demo"]), run(true, DemoScenario::LoggedIn));
        assert_eq!(parse_strs(&["--demo", "--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["-V"]), Ok(Command::Version));
        assert_eq!(
            parse_strs(&["--demo", "--spawned"]),
            Err(UsageError {
                argument: "--spawned".into()
            })
        );
    }

    #[test]
    fn parses_demo_scenarios() {
        assert_eq!(
            parse_strs(&["--demo-scenario", "kicked"]),
            run(true, DemoScenario::Kicked)
        );
        assert_eq!(
            parse_strs(&["--demo", "--demo-scenario=login-timeout"]),
            run(true, DemoScenario::LoginTimeout)
        );
        assert_eq!(
            parse_strs(&["--demo-scenario=nope"]),
            Err(UsageError {
                argument: "nope".into()
            })
        );
        assert_eq!(
            parse_strs(&["--demo-scenario"]),
            Err(UsageError {
                argument: "--demo-scenario".into()
            })
        );
        for (name, scenario) in DemoScenario::ALL {
            assert_eq!(DemoScenario::from_name(name), Some(scenario));
            assert!(crate::strings::USAGE.contains(name), "{name} in --help");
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
