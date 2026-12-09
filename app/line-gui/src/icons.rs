//! Icons of our own views. Each is a Hugeicons free SVG listed in `assets/hugeicons.tsv`
//! (gpui-ce.md §6.1); the kit's built-in names stay on `gpui_component::IconName`.

use gpui::SharedString;
use gpui_component::IconNamed;

/// An icon under `assets/icons/`, usable wherever the kit takes `impl Into<Icon>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppIcon {
    /// Notifications off (muted chat).
    BellOff,
    /// Key changed notice.
    Key,
    /// Copy link.
    Link,
    /// Encrypted chat, keyring.
    Lock,
    /// Log out.
    LogOut,
    /// Missed call.
    PhoneMissed,
    /// Call record.
    Phone,
    /// Pinned chat.
    Pin,
    /// The phone in login steps.
    Smartphone,
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            AppIcon::BellOff => "icons/bell-off.svg",
            AppIcon::Key => "icons/key-round.svg",
            AppIcon::Link => "icons/link.svg",
            AppIcon::Lock => "icons/lock.svg",
            AppIcon::LogOut => "icons/log-out.svg",
            AppIcon::PhoneMissed => "icons/phone-missed.svg",
            AppIcon::Phone => "icons/phone.svg",
            AppIcon::Pin => "icons/pin.svg",
            AppIcon::Smartphone => "icons/smartphone.svg",
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Assets;

    /// Every icon has its file; a missing row in `assets/hugeicons.tsv` would draw nothing.
    #[test]
    fn every_icon_is_shipped() {
        for icon in [
            AppIcon::BellOff,
            AppIcon::Key,
            AppIcon::Link,
            AppIcon::Lock,
            AppIcon::LogOut,
            AppIcon::PhoneMissed,
            AppIcon::Phone,
            AppIcon::Pin,
            AppIcon::Smartphone,
        ] {
            assert!(Assets::get(&icon.path()).is_some(), "{icon:?}");
        }
    }
}
