//! Files the composer sends: paths from the portal file picker or a drop, and pasted images,
//! which are written to `<runtime dir>/outgoing/` (tmpfs, mode 0700) because media crosses IPC
//! as paths (`docs/src/architecture/README.md`). A pasted file is removed once its outbox
//! entry is gone, or at the next start when no outbox entry names it.

use std::{
    collections::HashSet,
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{self, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

use gpui::{ClipboardEntry, ClipboardItem, Image};
use line_core::ClientMsgId;

use super::draft::AttachmentKind;
use crate::strings;

/// Subdirectory of the runtime directory that holds pasted images.
const OUTGOING_DIR: &str = "outgoing";

/// Prefix of pasted image files.
const PASTE_PREFIX: &str = "paste-";

/// A file waiting in the composer's tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The file.
    pub path: PathBuf,
    /// How it is sent.
    pub kind: AttachmentKind,
    /// Shown in the tray.
    pub name: String,
    /// A pasted image in [`outgoing_dir`], ours to delete.
    pub pasted: bool,
}

impl Attachment {
    /// A file the user picked or dropped.
    pub fn file(path: PathBuf) -> Self {
        Attachment {
            kind: AttachmentKind::of(&path),
            name: path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
            path,
            pasted: false,
        }
    }
}

/// `<runtime dir>/outgoing/`, where pasted images go.
pub fn outgoing_dir() -> Option<PathBuf> {
    line_ipc::RuntimeDir::resolve()
        .ok()
        .map(|dir| dir.path.join(OUTGOING_DIR))
}

/// What a paste holds besides text: files and images. Empty for a text-only paste.
pub enum Pasted {
    /// Copied files.
    Files(Vec<PathBuf>),
    /// Image data (a screenshot, an image copied from a browser).
    Image(Image),
}

/// The files and images of `item`; text entries are left to the text input.
pub fn pasted(item: &ClipboardItem) -> Vec<Pasted> {
    item.entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(Pasted::Image(image.clone())),
            ClipboardEntry::ExternalPaths(paths) => Some(Pasted::Files(paths.paths().to_vec())),
            ClipboardEntry::String(_) => None,
        })
        .collect()
}

/// Writes a pasted `image` into `dir` (created with mode 0700) as a new 0600 file and
/// returns it as an attachment.
pub fn write_pasted(dir: &Path, image: &Image) -> io::Result<Attachment> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    let file_name = format!(
        "{PASTE_PREFIX}{}.{}",
        ClientMsgId::new_random(),
        image.format.extension()
    );
    let path = dir.join(file_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(&image.bytes)?;
    Ok(Attachment {
        kind: AttachmentKind::Image,
        name: strings::PASTED_IMAGE.to_owned(),
        path,
        pasted: true,
    })
}

/// Removes the pasted images in `dir` that no outbox entry names (`keep`). Errors are
/// ignored: a file that stays is removed at the next start or at logout (tmpfs).
pub fn remove_orphans(dir: &Path, keep: &HashSet<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PASTE_PREFIX));
        if ours && !keep.contains(&path) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::ImageFormat;

    use super::*;

    /// A pasted image is a private file in a private directory; orphans are removed and
    /// files named by the outbox (or not made by us) stay.
    #[test]
    fn pasted_images_are_private_and_orphans_go() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("outgoing");
        let image = Image::from_bytes(ImageFormat::Png, b"\x89PNG synthetic".to_vec());
        let kept = write_pasted(&dir, &image).unwrap();
        let orphan = write_pasted(&dir, &image).unwrap();
        let foreign = dir.join("other.png");
        fs::write(&foreign, b"x").unwrap();

        assert_eq!(kept.kind, AttachmentKind::Image);
        assert!(kept.pasted && kept.path.extension() == Some("png".as_ref()));
        assert_eq!(fs::read(&kept.path).unwrap(), image.bytes);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&kept.path), 0o600);

        remove_orphans(&dir, &HashSet::from([kept.path.clone()]));
        assert!(kept.path.exists());
        assert!(!orphan.path.exists());
        assert!(foreign.exists());
    }
}
