//! Developer tool behind `scripts/bump-identity` (not shipped): bumps the pinned
//! `DESKTOPWIN_APP_VERSION` and the LINE for Windows version rows of the docs from LINE's
//! `update_info.json` (docs/src/prepare/line-api.md §1.1.1; contract:
//! docs/src/architecture/transport.md).
//!
//! Usage: `cargo run -p line-protocol --example bump_identity -- <update_info.json> <YYYY-MM-DD>`.
//! Reads only the manifest file it is given; never downloads anything.
//! Exit status: 0 when bumped or already current, 2 on errors.

use std::cmp::Ordering;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use line_protocol::identity::DESKTOPWIN_APP_VERSION;
use serde::Deserialize;

/// A `DESKTOPWIN` app version: four dot-separated numbers, compared numerically.
type Version = [u32; 4];

/// One line that names the pinned version: the only line of its file that starts with
/// `prefix`. `version` replaces the old version in it, `date` its one `YYYY-MM-DD` date.
struct Mention {
    prefix: &'static str,
    version: bool,
    date: bool,
}

/// A file with lines that name the pinned version, relative to the workspace root.
struct PinnedFile {
    path: &'static str,
    mentions: &'static [Mention],
}

const FILES: [PinnedFile; 3] = [
    PinnedFile {
        path: "crates/line-protocol/src/identity.rs",
        mentions: &[
            Mention {
                prefix: "/// `DESKTOPWIN` app version: newest LINE for Windows on ",
                version: false,
                date: true,
            },
            Mention {
                prefix: "pub const DESKTOPWIN_APP_VERSION: &str = ",
                version: true,
                date: false,
            },
        ],
    },
    PinnedFile {
        path: "docs/src/prepare/line-api.md",
        mentions: &[
            Mention {
                prefix: "| LINE for Windows | ",
                version: true,
                date: true,
            },
            Mention {
                prefix: "| C. B's format with today's version | ",
                version: true,
                date: false,
            },
            Mention {
                prefix: "| [LINE desktop `update_info.json`][win-update-info] | ",
                version: true,
                date: true,
            },
        ],
    },
    PinnedFile {
        path: "docs/src/architecture/transport.md",
        mentions: &[Mention {
            prefix: "| `DESKTOPWIN` | ",
            version: true,
            date: true,
        }],
    },
];

fn main() -> ExitCode {
    match run() {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bump-identity: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<String, String> {
    let mut args = std::env::args().skip(1);
    let (Some(manifest), Some(date), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: bump_identity <update_info.json> <YYYY-MM-DD>".to_owned());
    };
    if !is_date(date.as_bytes()) {
        return Err(format!("`{date}` is not a YYYY-MM-DD date"));
    }
    let manifest = fs::read_to_string(&manifest).map_err(|e| format!("{manifest}: {e}"))?;
    let (newest, newest_text) = newest_version(&manifest)?;
    let pinned = parse_version(DESKTOPWIN_APP_VERSION)
        .ok_or("the pinned DESKTOPWIN_APP_VERSION is not a DESKTOPWIN version")?;
    match newest.cmp(&pinned) {
        Ordering::Equal => {
            return Ok(format!(
                "DESKTOPWIN_APP_VERSION {DESKTOPWIN_APP_VERSION} is current; nothing changed"
            ));
        }
        Ordering::Less => {
            return Err(format!(
                "the manifest's newest version {newest_text} is older than the pinned \
                 {DESKTOPWIN_APP_VERSION}; check the manifest by hand"
            ));
        }
        Ordering::Greater => {}
    }

    // Rewrite every file in memory first, so a stale doc leaves all of them untouched.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut rewritten = Vec::with_capacity(FILES.len());
    for file in &FILES {
        let path = root.join(file.path);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", file.path))?;
        let text = rewrite(
            &text,
            file.mentions,
            DESKTOPWIN_APP_VERSION,
            &newest_text,
            &date,
        )
        .map_err(|e| format!("{}: {e}", file.path))?;
        rewritten.push((path, text));
    }
    for (path, text) in rewritten {
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(format!(
        "DESKTOPWIN_APP_VERSION {DESKTOPWIN_APP_VERSION} -> {newest_text} ({date}); review the \
         diff and run scripts/check.sh"
    ))
}

/// The parts of `update_info.json` the tool reads; other fields are ignored.
#[derive(Deserialize)]
struct Manifest {
    infos: Vec<Info>,
}

#[derive(Deserialize)]
struct Info {
    version: String,
    /// `"x86"` on 32-bit builds; null or absent on x64.
    #[serde(rename = "systemType", default)]
    system_type: Option<String>,
    /// `"*"`, or one region such as `"ko-kr"` that gets a version first.
    #[serde(default)]
    region: Option<String>,
}

impl Info {
    /// Whether the official x64 client in Japan is offered this entry (line-api.md §1.1.1;
    /// the region rule is [INFERENCE]).
    fn offered_to_japan_x64(&self) -> bool {
        self.system_type.is_none()
            && self
                .region
                .as_deref()
                .is_none_or(|region| region == "*" || region.eq_ignore_ascii_case("ja-jp"))
    }
}

/// The highest version among the entries [`Info::offered_to_japan_x64`] keeps.
fn newest_version(manifest: &str) -> Result<(Version, String), String> {
    let manifest: Manifest =
        serde_json::from_str(manifest).map_err(|e| format!("update_info.json: {e}"))?;
    let mut newest: Option<(Version, String)> = None;
    for info in manifest.infos {
        if !info.offered_to_japan_x64() {
            continue;
        }
        let version = parse_version(&info.version).ok_or_else(|| {
            format!(
                "entry version `{}` is not a DESKTOPWIN version",
                info.version
            )
        })?;
        if newest.as_ref().is_none_or(|(best, _)| version > *best) {
            newest = Some((version, info.version));
        }
    }
    newest.ok_or_else(|| "no x64 entry for region `*` or `ja-jp`".to_owned())
}

fn parse_version(value: &str) -> Option<Version> {
    let mut parts = value.split('.');
    let mut version = [0; 4];
    for slot in &mut version {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

/// `YYYY-MM-DD` (digits only; the calendar is not checked).
fn is_date(value: &[u8]) -> bool {
    value.len() == 10
        && value.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// `text` with each mention's line updated. Fails unless every mention matches exactly one
/// line, which holds the old version (when `version`) and exactly one date (when `date`).
fn rewrite(
    text: &str,
    mentions: &[Mention],
    old: &str,
    new: &str,
    date: &str,
) -> Result<String, String> {
    let mut seen = vec![0_usize; mentions.len()];
    let mut out = String::with_capacity(text.len() + mentions.len() * new.len());
    for line in text.split_inclusive('\n') {
        let Some(i) = mentions.iter().position(|m| line.starts_with(m.prefix)) else {
            out.push_str(line);
            continue;
        };
        seen[i] += 1;
        let mention = &mentions[i];
        let mut line = line.to_owned();
        if mention.version {
            if !line.contains(old) {
                return Err(format!("`{}…` does not name {old}", mention.prefix));
            }
            line = line.replace(old, new);
        }
        if mention.date {
            let mut dates = (0..line.len().saturating_sub(9))
                .filter(|&at| is_date(&line.as_bytes()[at..at + 10]));
            let (Some(at), None) = (dates.next(), dates.next()) else {
                return Err(format!("`{}…` needs exactly one date", mention.prefix));
            };
            line.replace_range(at..at + 10, date);
        }
        out.push_str(&line);
    }
    if let Some((mention, count)) = mentions.iter().zip(&seen).find(|(_, n)| **n != 1) {
        return Err(format!(
            "{count} lines start with `{}`; expected one",
            mention.prefix
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: &str = "30.1.0.5050";
    const DATE: &str = "2027-01-15";

    #[test]
    fn picks_the_newest_x64_version_offered_in_japan() {
        // Synthetic manifest in the shape of the real one: a newer x86 entry, a newer entry for
        // one other region, and versions that sort wrongly as text (999 vs 5050).
        let (version, text) = newest_version(include_str!("update_info.json")).unwrap();
        assert_eq!(text, NEW);
        assert_eq!(version, [30, 1, 0, 5050]);
    }

    #[test]
    fn rewrites_every_pinned_mention_of_the_current_files() {
        let files = [
            include_str!("../../src/identity.rs"),
            include_str!("../../../../docs/src/prepare/line-api.md"),
            include_str!("../../../../docs/src/architecture/transport.md"),
        ];
        for (file, text) in FILES.iter().zip(files) {
            let out = rewrite(text, file.mentions, DESKTOPWIN_APP_VERSION, NEW, DATE)
                .unwrap_or_else(|e| panic!("{}: {e}", file.path));
            for mention in file.mentions {
                let line = out.lines().find(|l| l.starts_with(mention.prefix)).unwrap();
                assert!(!line.contains(DESKTOPWIN_APP_VERSION), "{line}");
                assert_eq!(line.contains(NEW), mention.version, "{line}");
                assert_eq!(line.contains(DATE), mention.date, "{line}");
            }
        }
        let identity = rewrite(
            files[0],
            FILES[0].mentions,
            DESKTOPWIN_APP_VERSION,
            NEW,
            DATE,
        )
        .unwrap();
        assert!(identity.contains("pub const DESKTOPWIN_APP_VERSION: &str = \"30.1.0.5050\";"));
    }

    #[test]
    fn a_missing_or_duplicated_row_is_an_error() {
        let mentions = &FILES[2].mentions[..1];
        let row = format!("| `DESKTOPWIN` | `{DESKTOPWIN_APP_VERSION}` | on 2026-12-03 |\n");
        assert!(rewrite("# Transport\n", mentions, DESKTOPWIN_APP_VERSION, NEW, DATE).is_err());
        assert!(rewrite(&row.repeat(2), mentions, DESKTOPWIN_APP_VERSION, NEW, DATE).is_err());
        assert_eq!(
            rewrite(&row, mentions, DESKTOPWIN_APP_VERSION, NEW, DATE).unwrap(),
            "| `DESKTOPWIN` | `30.1.0.5050` | on 2027-01-15 |\n"
        );
    }
}
