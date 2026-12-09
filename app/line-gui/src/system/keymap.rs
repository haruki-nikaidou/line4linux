//! App-wide actions and the base keymap.
//!
//! Ctrl-Space toggles fcitx5 and most other input methods, so no binding of ours or of the
//! component kit may claim it (gpui-ce.md §4.1, §8.4).

use gpui::{App, KeyBinding, Keystroke, actions};

actions!(
    line4linux,
    [
        /// Quits the GUI. The daemon keeps running.
        Quit,
        /// Selects the chat above the selected one in the chat list.
        SelectPrevChat,
        /// Selects the chat below the selected one in the chat list.
        SelectNextChat,
        /// Focuses the chat-list search entry.
        FocusSearch,
        /// Opens the settings screen.
        OpenSettings,
        /// Closes the settings screen.
        CloseSettings,
    ]
);

/// Key context of the main window content while logged in.
pub const MAIN_CONTEXT: &str = "Main";

/// Key context of the focused chat list.
pub const CHAT_LIST_CONTEXT: &str = "ChatList";

/// Key context of the settings screen.
pub const SETTINGS_CONTEXT: &str = "Settings";

/// Registers the app-wide actions and binds the base keymap. Call after
/// `gpui_component::init`, which installs the kit's own bindings.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("alt-up", SelectPrevChat, Some(MAIN_CONTEXT)),
        KeyBinding::new("alt-down", SelectNextChat, Some(MAIN_CONTEXT)),
        KeyBinding::new("ctrl-k", FocusSearch, Some(MAIN_CONTEXT)),
        KeyBinding::new("ctrl-,", OpenSettings, Some(MAIN_CONTEXT)),
        KeyBinding::new("escape", CloseSettings, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("up", SelectPrevChat, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("down", SelectNextChat, Some(CHAT_LIST_CONTEXT)),
    ]);
    remove_ime_toggle_bindings(cx);
}

/// The keystroke reserved for the input method.
fn ime_toggle() -> Keystroke {
    Keystroke::parse("ctrl-space").expect("valid keystroke")
}

fn claims_ime_toggle(binding: &KeyBinding) -> bool {
    let toggle = ime_toggle();
    binding.keystrokes().iter().any(|keystroke| {
        keystroke.modifiers() == &toggle.modifiers && keystroke.key() == toggle.key
    })
}

/// Drops every binding that uses Ctrl-Space. The keymap has no per-binding removal, so it is
/// rebuilt from the remaining bindings in their original order (which is their precedence).
fn remove_ime_toggle_bindings(cx: &mut App) {
    let keymap = cx.key_bindings();
    let kept: Vec<KeyBinding> = {
        let keymap = keymap.borrow();
        if !keymap.bindings().any(claims_ime_toggle) {
            return;
        }
        keymap
            .bindings()
            .filter(|binding| !claims_ime_toggle(binding))
            .cloned()
            .collect()
    };
    cx.clear_key_bindings();
    cx.bind_keys(kept);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    actions!(keymap_test, [ShowPalette]);

    #[gpui::test]
    fn ctrl_space_is_left_to_the_input_method(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([
                KeyBinding::new("ctrl-space", ShowPalette, Some("Input")),
                KeyBinding::new("ctrl-a", ShowPalette, Some("Input")),
            ]);
            init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            assert!(!keymap.bindings().any(claims_ime_toggle));
            assert!(
                keymap
                    .bindings()
                    .any(|binding| binding.action().as_any().is::<ShowPalette>())
            );
            assert!(
                keymap
                    .bindings()
                    .any(|binding| binding.action().as_any().is::<Quit>())
            );
        });
    }
}
