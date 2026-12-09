//! The identity override fields (line-api.md §1.1.1): one text input per overridable value
//! of the identity profile, filled from the daemon's settings.

use gpui::{AppContext as _, Context, Entity, SharedString, Window};
use gpui_component::input::InputState;
use line_core::IdentityOverride;

use crate::strings;

/// The inputs and the override they were last filled from.
pub struct IdentityFields {
    app_version: Entity<InputState>,
    system_version: Entity<InputState>,
    hostname: Entity<InputState>,
    model: Entity<InputState>,
    /// What the daemon stores; the inputs are refilled when it changes.
    shown: IdentityOverride,
}

impl IdentityFields {
    /// Empty inputs; [`Self::follow`] fills them.
    pub fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let mut input =
            || cx.new(|cx| InputState::new(window, cx).placeholder(strings::IDENTITY_DEFAULT));
        Self {
            app_version: input(),
            system_version: input(),
            hostname: input(),
            model: input(),
            shown: IdentityOverride::default(),
        }
    }

    /// The inputs with their labels, in display order.
    pub fn inputs(&self) -> [(&'static str, &Entity<InputState>); 4] {
        [
            (strings::IDENTITY_APP_VERSION, &self.app_version),
            (strings::IDENTITY_SYSTEM_VERSION, &self.system_version),
            (strings::IDENTITY_HOSTNAME, &self.hostname),
            (strings::IDENTITY_MODEL, &self.model),
        ]
    }

    /// Refills the inputs when the daemon's `stored` override is not the one they show, which
    /// also drops unsaved typing then.
    pub fn follow<V: 'static>(
        &mut self,
        stored: &IdentityOverride,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if *stored == self.shown {
            return;
        }
        self.shown = stored.clone();
        let IdentityOverride {
            app_version,
            system_version,
            hostname,
            model,
        } = stored;
        for (input, value) in [
            (&self.app_version, app_version),
            (&self.system_version, system_version),
            (&self.hostname, hostname),
            (&self.model, model),
        ] {
            let value = SharedString::from(value.clone().unwrap_or_default());
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// The override the inputs describe: trimmed values, an empty input keeps the default.
    pub fn typed(&self, cx: &gpui::App) -> IdentityOverride {
        let value = |input: &Entity<InputState>| {
            let value = input.read(cx).value();
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        };
        IdentityOverride {
            app_version: value(&self.app_version),
            system_version: value(&self.system_version),
            hostname: value(&self.hostname),
            model: value(&self.model),
        }
    }

    /// The override the daemon stores.
    pub fn shown(&self) -> &IdentityOverride {
        &self.shown
    }
}
