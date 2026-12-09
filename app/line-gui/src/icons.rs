//! Icons of our own views. Each is a Hugeicons free SVG listed in `assets/hugeicons.tsv`
//! (gpui-ce.md §6.1); the kit's built-in names stay on `gpui_component::IconName`.

use gpui::SharedString;
use gpui_component::IconNamed;

/// An icon under `assets/icons/`, usable wherever the kit takes `impl Into<Icon>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppIcon {
    /// Attach a file.
    Attachment,
    /// Notifications off (muted chat).
    BellOff,
    /// The emoji and sticker panel, and its emoji tab.
    Emoji,
    /// A pasted or picked image in the composer tray.
    Image,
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
    /// Reply to a message.
    Reply,
    /// Send a message.
    Send,
    /// The phone in login steps.
    Smartphone,
    /// The panel's stickers tab.
    Sticker,
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            AppIcon::Attachment => "icons/paperclip.svg",
            AppIcon::BellOff => "icons/bell-off.svg",
            AppIcon::Emoji => "icons/smile.svg",
            AppIcon::Image => "icons/image.svg",
            AppIcon::Key => "icons/key-round.svg",
            AppIcon::Link => "icons/link.svg",
            AppIcon::Lock => "icons/lock.svg",
            AppIcon::LogOut => "icons/log-out.svg",
            AppIcon::PhoneMissed => "icons/phone-missed.svg",
            AppIcon::Phone => "icons/phone.svg",
            AppIcon::Pin => "icons/pin.svg",
            AppIcon::Reply => "icons/reply.svg",
            AppIcon::Send => "icons/send.svg",
            AppIcon::Smartphone => "icons/smartphone.svg",
            AppIcon::Sticker => "icons/sticker.svg",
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
            AppIcon::Attachment,
            AppIcon::BellOff,
            AppIcon::Emoji,
            AppIcon::Image,
            AppIcon::Key,
            AppIcon::Link,
            AppIcon::Lock,
            AppIcon::LogOut,
            AppIcon::PhoneMissed,
            AppIcon::Phone,
            AppIcon::Pin,
            AppIcon::Reply,
            AppIcon::Send,
            AppIcon::Smartphone,
            AppIcon::Sticker,
        ] {
            assert!(Assets::get(&icon.path()).is_some(), "{icon:?}");
        }
    }
}
