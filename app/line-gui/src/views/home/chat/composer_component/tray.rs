//! Attachments waiting to be sent: added from the portal file picker, a drop on the chat or a
//! paste, and shown in a tray above the input.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext as _, Context, IntoElement as _, ParentElement as _, PathPromptOptions,
    Styled as _, Window, div,
};
use gpui_component::{
    Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
};
use tracing::warn;

use crate::icons::AppIcon;
use crate::{strings, theme::Tokens};

use super::ComposerView;
use super::attach::{self, Attachment, Pasted};
use super::draft::AttachmentKind;

impl ComposerView {
    /// Adds the files among `paths` (directories are skipped) to the tray.
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.chat.is_none() {
            return;
        }
        for path in paths {
            if path.is_file() && !self.attachments.iter().any(|a| a.path == path) {
                self.attachments.push(Attachment::file(path));
            }
        }
        cx.notify();
    }

    /// Takes the files and images of a paste (its text is left to the input).
    pub(super) fn paste(
        &mut self,
        pasted: Vec<Pasted>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for item in pasted {
            match item {
                Pasted::Files(paths) => self.attach_paths(paths, cx),
                Pasted::Image(image) => {
                    let Some(dir) = self.outgoing_dir.clone() else {
                        window.push_notification(Notification::error(strings::PASTE_FAILED), cx);
                        continue;
                    };
                    let written =
                        cx.background_spawn(async move { attach::write_pasted(&dir, &image) });
                    cx.spawn_in(window, async move |this, cx| {
                        let written = written.await;
                        let _ = this.update_in(cx, |this, window, cx| match written {
                            Ok(attachment) if this.chat.is_some() => {
                                this.attachments.push(attachment);
                                cx.notify();
                            }
                            Ok(attachment) => {
                                let _ = std::fs::remove_file(attachment.path);
                            }
                            Err(error) => {
                                warn!("pasted image not saved: {error}");
                                window.push_notification(
                                    Notification::error(strings::PASTE_FAILED),
                                    cx,
                                );
                            }
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.attachments.len() {
            let attachment = self.attachments.remove(ix);
            if attachment.pasted {
                let _ = std::fs::remove_file(attachment.path);
            }
            cx.notify();
        }
    }

    pub(super) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(strings::FILE_PICKER_TITLE.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.attach_paths(paths, cx),
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    warn!("file picker failed: {error:#}");
                    window.push_notification(Notification::error(strings::FILE_PICKER_FAILED), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn tray(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.attachments.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(self.attachments.iter().enumerate().map(|(ix, attachment)| {
                    let icon: Icon = match attachment.kind {
                        AttachmentKind::Image => Icon::new(AppIcon::Image),
                        AttachmentKind::Video | AttachmentKind::Audio | AttachmentKind::File => {
                            Icon::new(IconName::File)
                        }
                    };
                    h_flex()
                        .gap_1()
                        .pl_2()
                        .rounded_md()
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_xs()
                        .child(icon.xsmall().text_color(t.text_muted))
                        .child(div().max_w_48().truncate().child(attachment.name.clone()))
                        .child(
                            Button::new(("remove-attachment", ix))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(strings::REMOVE_ATTACHMENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_attachment(ix, cx)
                                })),
                        )
                }))
                .into_any_element(),
        )
    }
}
