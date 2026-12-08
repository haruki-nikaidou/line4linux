//! The application's asset source: Hugeicons free icons (MIT) under the `icons/*.svg` paths that
//! gpui-component's `IconName` asks for, so every widget draws Hugeicons instead of the kit's
//! Lucide set. `assets/hugeicons.tsv` maps each path to its Hugeicons name and
//! `scripts/sync-hugeicons` refreshes the files (gpui-ce.md §6.1).

use std::borrow::Cow;

use anyhow::anyhow;
use gpui::{AssetSource, Result, SharedString};

#[derive(rust_embed::RustEmbed)]
#[folder = "assets"]
#[include = "icons/*.svg"]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // `Icon::empty()` has an empty path and draws nothing.
        if path.is_empty() {
            return Ok(None);
        }
        Self::get(path)
            .map(|file| Some(file.data))
            .ok_or_else(|| anyhow!("no asset at {path:?}"))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|name| name.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gpui-component bump that adds an icon must add a row to `assets/hugeicons.tsv`;
    /// otherwise that widget would draw nothing.
    #[test]
    fn covers_every_component_icon() {
        let missing: Vec<_> = gpui_component_assets::Assets::iter()
            .filter(|path| Assets::get(path).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "map these in assets/hugeicons.tsv: {missing:?}"
        );
    }
}
