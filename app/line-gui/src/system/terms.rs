//! Whether the user has read the first-run notice about LINE's Terms of Use and the ban risk
//! (prior-art.md §4.4 item 7). GUI-local preference data: a marker file under
//! `$XDG_STATE_HOME/line4linux/`, holding the notice version that was accepted.

use std::{fs, io, path::PathBuf};

use gpui::Global;
use line_ipc::XDG_SUBDIR;

/// Bump when the notice text changes materially, so it is shown again.
const VERSION: &str = "1";

/// File name of the marker.
const FILE_NAME: &str = "terms-notice";

/// The acknowledgement state, a gpui global.
#[derive(Debug, Clone)]
pub struct TermsNotice {
    path: Option<PathBuf>,
    accepted: bool,
}

impl Global for TermsNotice {}

impl TermsNotice {
    /// Reads the marker under the user's state directory. Without one (no `$HOME`), the
    /// notice is shown every time.
    pub fn load() -> Self {
        Self::at(dirs::state_dir().map(|dir| dir.join(XDG_SUBDIR).join(FILE_NAME)))
    }

    /// Reads the marker at `path`.
    pub fn at(path: Option<PathBuf>) -> Self {
        let accepted = path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .is_some_and(|text| text.trim() == VERSION);
        Self { path, accepted }
    }

    /// Whether the current notice was accepted.
    pub fn accepted(&self) -> bool {
        self.accepted
    }

    /// Records the acceptance. It counts for this run even if the marker cannot be written.
    pub fn accept(&mut self) -> io::Result<()> {
        self.accepted = true;
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, format!("{VERSION}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acceptance_is_remembered_per_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("line4linux").join(FILE_NAME);
        let mut notice = TermsNotice::at(Some(path.clone()));
        assert!(!notice.accepted());
        notice.accept().unwrap();
        assert!(notice.accepted());
        assert!(TermsNotice::at(Some(path.clone())).accepted());

        // An older (or unknown) version shows the notice again.
        fs::write(&path, "0\n").unwrap();
        assert!(!TermsNotice::at(Some(path)).accepted());
        let mut nowhere = TermsNotice::at(None);
        nowhere.accept().unwrap();
        assert!(nowhere.accepted());
    }
}
