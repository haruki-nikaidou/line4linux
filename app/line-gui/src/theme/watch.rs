//! Hot reload of the theme file by polling its mtime once a second (ui-oklch.md §5.5).
//!
//! Polling needs no `notify` dependency and survives editors that save by renaming a temp
//! file over the original. The stat and the parse run on the background executor; the result
//! is applied on the main thread.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, AsyncApp};

use super::load;

/// How often the file is checked.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// What the file looked like at the last check: `None` when it did not exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp(Option<(SystemTime, u64)>);

impl Stamp {
    /// Reads the modification time and size of `path`.
    pub fn of(path: &Path) -> Self {
        let metadata = std::fs::metadata(path).ok();
        Self(metadata.and_then(|m| Some((m.modified().ok()?, m.len()))))
    }
}

/// Polls `path` forever; when its stamp differs from `last`, reloads it and hands the result
/// to [`super::reloaded`].
pub fn spawn(path: Arc<Path>, mut last: Stamp, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let executor = cx.background_executor().clone();
        loop {
            executor.timer(POLL_INTERVAL).await;
            let target = path.clone();
            let changed = executor
                .spawn(async move {
                    let now = Stamp::of(&target);
                    (now != last).then(|| (now, load::load(&target)))
                })
                .await;
            if let Some((now, result)) = changed {
                last = now;
                cx.update(|cx| super::reloaded(&path, result, cx));
            }
        }
    })
    .detach();
}
