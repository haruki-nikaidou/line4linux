//! The sidebar's heading and its account menu.

use gpui::{FontWeight, IntoElement, ParentElement as _, Styled as _, div};
use gpui_component::{
    IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
};

use crate::icons::AppIcon;
use crate::system::keymap::OpenSettings;
use crate::views::auth::logout::confirm_logout;
use crate::{strings, theme::Tokens};

/// The heading, with the account menu that offers the settings and the logout.
pub fn header(t: &Tokens) -> impl IntoElement {
    h_flex()
        .px_4()
        .py_3()
        .gap_2()
        .child(
            div()
                .flex_1()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .child(strings::CHATS),
        )
        .child(
            Button::new("account-menu")
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip(strings::MENU)
                .dropdown_menu(|menu, _, _| {
                    menu.item(
                        PopupMenuItem::new(strings::SETTINGS)
                            .icon(IconName::Settings)
                            .action(Box::new(OpenSettings)),
                    )
                    .item(
                        PopupMenuItem::new(strings::LOGOUT)
                            .icon(AppIcon::LogOut)
                            .on_click(|_, window, cx| confirm_logout(window, cx)),
                    )
                }),
        )
        .text_color(t.text)
}
