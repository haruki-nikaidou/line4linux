//! The composer's pure parts: inline token ids, the outgoing text with its mention and emoji
//! ranges (UTF-16, built through `line-core`), the `@` query under the caret, a newline the
//! input method committed as text, what Enter does, and attachment kinds.

use std::{ops::Range, path::Path, path::PathBuf};

use gpui_component::input::{InlineToken, InlineTokenSpan, InputContent};
use line_core::{
    EmojiPackage, EnterKey, Mention, MentionTarget, Mid, OutgoingContent, Redacted, Sticon,
    objects::content::byte_to_utf16,
};

/// The text an inline LINE emoji stands for in the message body. The demo's fixtures and
/// LINE's Messaging API use `$` [INFERENCE: the Talk wire does the same].
pub const EMOJI_PLACEHOLDER: &str = "$";

/// Visible text of a mention of everyone [INFERENCE: what LINE shows].
pub const MENTION_ALL_TEXT: &str = "@All";

/// Resource type of the emoji we send (animated emoji are post-MVP).
const EMOJI_RESOURCE_TYPE: &str = "STATIC";

/// Longest `@` query that keeps the mention picker open, in chars.
const MAX_MENTION_QUERY: usize = 20;

const MENTION_PREFIX: &str = "m:";
const MENTION_ALL_ID: &str = "m:all";
const EMOJI_PREFIX: &str = "e:";

/// What an inline token stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenRef {
    /// A mention.
    Mention(MentionTarget),
    /// An inline LINE emoji.
    Emoji {
        /// Product id.
        product_id: String,
        /// Emoji id.
        sticon_id: String,
        /// Product version.
        version: Option<u32>,
    },
}

/// The token of a mention of `target`, shown as `@name`.
pub fn mention_token(target: &MentionTarget, name: &str) -> Option<InlineToken> {
    let (id, text) = match target {
        MentionTarget::User(mid) => {
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
            if name.trim().is_empty() {
                return None;
            }
            (format!("{MENTION_PREFIX}{mid}"), format!("@{name}"))
        }
        MentionTarget::All => (MENTION_ALL_ID.to_owned(), MENTION_ALL_TEXT.to_owned()),
    };
    Some(InlineToken::new(id, text))
}

/// The token of emoji `sticon_id` of `package`; `label` is what shows without its image.
pub fn emoji_token(package: &EmojiPackage, sticon_id: &str, label: &str) -> InlineToken {
    let version = package.version.map_or_else(String::new, |v| v.to_string());
    InlineToken::new(
        format!("{EMOJI_PREFIX}{}:{sticon_id}:{version}", package.product_id),
        EMOJI_PLACEHOLDER,
    )
    .with_label(label.to_owned())
}

/// What the token with `id` stands for; `None` for ids this composer did not make.
pub fn parse_token(id: &str) -> Option<TokenRef> {
    if id == MENTION_ALL_ID {
        return Some(TokenRef::Mention(MentionTarget::All));
    }
    if let Some(mid) = id.strip_prefix(MENTION_PREFIX) {
        return Mid::parse(mid)
            .ok()
            .map(|mid| TokenRef::Mention(MentionTarget::User(mid)));
    }
    let mut parts = id.strip_prefix(EMOJI_PREFIX)?.split(':');
    let (product_id, sticon_id, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || product_id.is_empty() || sticon_id.is_empty() {
        return None;
    }
    Some(TokenRef::Emoji {
        product_id: product_id.to_owned(),
        sticon_id: sticon_id.to_owned(),
        version: if version.is_empty() {
            None
        } else {
            Some(version.parse().ok()?)
        },
    })
}

/// The text message for the composer's content, without surrounding whitespace, with its
/// mentions and emoji as UTF-16 ranges; `None` when there is nothing to send.
pub fn outgoing_text(content: &InputContent) -> Option<OutgoingContent> {
    let text = content.text().as_ref();
    let body = text.trim();
    if body.is_empty() {
        return None;
    }
    let offset = text.len() - text.trim_start().len();
    let mut mentions = Vec::new();
    let mut sticons = Vec::new();
    for span in content.tokens() {
        let range = span.range();
        // Tokens are never whitespace, so they lie inside the trimmed body.
        let Some(range) = range
            .start
            .checked_sub(offset)
            .zip(range.end.checked_sub(offset))
            .map(|(start, end)| start..end)
            .filter(|r| r.end <= body.len())
        else {
            continue;
        };
        match parse_token(span.token().id()) {
            Some(TokenRef::Mention(target)) => {
                mentions.extend(Mention::from_byte_range(body, range, target));
            }
            Some(TokenRef::Emoji {
                product_id,
                sticon_id,
                version,
            }) => {
                let (Some(start), Some(end)) = (
                    byte_to_utf16(body, range.start),
                    byte_to_utf16(body, range.end),
                ) else {
                    continue;
                };
                sticons.push(Sticon {
                    start,
                    end,
                    product_id,
                    sticon_id,
                    version,
                    resource_type: Some(EMOJI_RESOURCE_TYPE.to_owned()),
                });
            }
            None => {}
        }
    }
    Some(OutgoingContent::Text {
        text: Redacted::new(body.to_owned()),
        mentions,
        sticons,
    })
}

/// The `@query` that ends at `cursor` (a byte offset into `text`), as a byte range from the
/// `@`; `None` when the caret is not in one. The query has no whitespace and does not touch
/// a token.
pub fn mention_query(
    text: &str,
    cursor: usize,
    tokens: &[InlineTokenSpan],
) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().any(char::is_whitespace) || query.chars().count() > MAX_MENTION_QUERY {
        return None;
    }
    let range = at..cursor;
    let touches_token = tokens.iter().any(|span| {
        let token = span.range();
        token.start < range.end && range.start < token.end
    });
    (!touches_token).then_some(range)
}

/// Where `new` is `old` with one `"\n"` inserted (the byte offset), if that is all that
/// changed. fcitx5 commits Enter as the text `"\n"` on Wayland (gpui-ce.md §4.1).
pub fn inserted_newline(old: &str, new: &str) -> Option<usize> {
    if new.len() != old.len() + 1 {
        return None;
    }
    let prefix = old
        .char_indices()
        .zip(new.chars())
        .find(|((_, a), b)| a != b)
        .map_or(old.len(), |((ix, _), _)| ix);
    (new[prefix..].starts_with('\n') && new[prefix + 1..] == old[prefix..]).then_some(prefix)
}

/// Whether an Enter press sends (else it inserts a newline): Ctrl+Enter always sends,
/// Shift+Enter never does, plain Enter follows the setting.
pub fn enter_sends(mode: EnterKey, shift: bool, ctrl: bool) -> bool {
    ctrl || (!shift && mode == EnterKey::Send)
}

/// One person (or everyone) the mention picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Who.
    pub target: MentionTarget,
    /// The name shown in the list and after the `@`.
    pub name: String,
}

/// The candidates matching `query` (case-insensitive substring of the name; everyone also
/// matches "all"), in the given order, at most `limit`.
pub fn filter_candidates<'a>(
    candidates: &'a [Candidate],
    query: &str,
    limit: usize,
) -> Vec<&'a Candidate> {
    let query = query.to_lowercase();
    candidates
        .iter()
        .filter(|c| {
            c.name.to_lowercase().contains(&query)
                || (c.target == MentionTarget::All && "all".starts_with(&query))
        })
        .take(limit)
        .collect()
}

/// How a file is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    /// A photo.
    Image,
    /// A video.
    Video,
    /// A voice or audio message.
    Audio,
    /// Any other file.
    File,
}

impl AttachmentKind {
    /// The kind for `path`, by its extension.
    pub fn of(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" => Self::Image,
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" => Self::Video,
            "m4a" | "mp3" | "aac" | "wav" | "ogg" | "oga" | "opus" | "flac" => Self::Audio,
            _ => Self::File,
        }
    }

    /// The message for a file of this kind.
    pub fn content(self, path: PathBuf) -> OutgoingContent {
        match self {
            Self::Image => OutgoingContent::Image { path },
            Self::Video => OutgoingContent::Video { path },
            Self::Audio => OutgoingContent::Audio { path },
            Self::File => OutgoingContent::File { path },
        }
    }
}

#[cfg(test)]
mod tests {
    use line_core::objects::content::utf16_to_byte;

    use super::*;

    fn mid(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn package() -> EmojiPackage {
        EmojiPackage {
            product_id: "5ac1bfd5040ab15980c9b435".into(),
            version: Some(1),
            name: "デモ".into(),
            emojis: vec!["001".into(), "002".into()],
        }
    }

    /// Mentions and emoji become UTF-16 ranges of the trimmed text, through surrogate
    /// pairs and multi-byte Japanese, and the ranges cover exactly `@name` and `$`.
    #[test]
    fn builds_utf16_ranges_after_trimming() {
        let taro = mention_token(&MentionTarget::User(mid(1)), "太郎").unwrap();
        let all = mention_token(&MentionTarget::All, "全員").unwrap();
        let emoji = emoji_token(&package(), "002", "絵文字");
        // "  😀 @太郎 さん$ @All\n" with the tokens in place.
        let text = "  😀 @太郎 さん$ @All\n";
        let at = |needle: &str| {
            let start = text.find(needle).unwrap();
            start..start + needle.len()
        };
        let content = InputContent::new(text)
            .with_token(at("@太郎"), taro)
            .unwrap()
            .with_token(at("$"), emoji)
            .unwrap()
            .with_token(at("@All"), all)
            .unwrap();
        let Some(OutgoingContent::Text {
            text: body,
            mentions,
            sticons,
        }) = outgoing_text(&content)
        else {
            panic!("expected a text message");
        };
        let body = body.expose();
        assert_eq!(body, "😀 @太郎 さん$ @All");
        let slice = |start: u32, end: u32| {
            &body[utf16_to_byte(body, start).unwrap()..utf16_to_byte(body, end).unwrap()]
        };
        // 😀 is two UTF-16 units, so "@太郎" starts at 3.
        assert_eq!((mentions[0].start, mentions[0].end), (3, 6));
        assert_eq!(slice(mentions[0].start, mentions[0].end), "@太郎");
        assert_eq!(mentions[0].target, MentionTarget::User(mid(1)));
        assert_eq!(slice(mentions[1].start, mentions[1].end), "@All");
        assert_eq!(mentions[1].target, MentionTarget::All);
        assert_eq!(slice(sticons[0].start, sticons[0].end), "$");
        assert_eq!(sticons[0].sticon_id, "002");
        assert_eq!(sticons[0].version, Some(1));
    }

    #[test]
    fn blank_content_sends_nothing() {
        assert_eq!(outgoing_text(&InputContent::new(" \n　\n")), None);
    }

    #[test]
    fn token_ids_round_trip_and_foreign_ids_are_ignored() {
        let token = emoji_token(&package(), "001", "絵文字");
        assert_eq!(
            parse_token(token.id()),
            Some(TokenRef::Emoji {
                product_id: package().product_id,
                sticon_id: "001".into(),
                version: Some(1),
            })
        );
        let token = mention_token(&MentionTarget::User(mid(2)), "a\u{7}b").unwrap();
        assert_eq!(token.text().as_ref(), "@ab");
        assert_eq!(
            parse_token(token.id()),
            Some(TokenRef::Mention(MentionTarget::User(mid(2))))
        );
        assert_eq!(mention_token(&MentionTarget::User(mid(2)), "\u{7}"), None);
        for foreign in ["", "x:1", "m:notamid", "e:p:1", "e:p:1:x", "e::1:1"] {
            assert_eq!(parse_token(foreign), None, "{foreign}");
        }
    }

    #[test]
    fn mention_query_under_the_caret() {
        let text = "こんにちは@たろ";
        assert_eq!(mention_query(text, text.len(), &[]), Some(15..text.len()));
        assert_eq!(mention_query("@", 1, &[]), Some(0..1));
        // A space ends the query; the caret before the @ is not in one.
        assert_eq!(mention_query("@た ろ", "@た ろ".len(), &[]), None);
        assert_eq!(mention_query("a@b", 1, &[]), None);
        // An @ inside a mention token does not start a query.
        let content = InputContent::new("@太郎")
            .with_token(
                0.."@太郎".len(),
                mention_token(&MentionTarget::User(mid(1)), "太郎").unwrap(),
            )
            .unwrap();
        assert_eq!(
            mention_query("@太郎", "@太郎".len(), content.tokens()),
            None
        );
    }

    #[test]
    fn spots_a_committed_newline() {
        assert_eq!(inserted_newline("あいう", "あい\nう"), Some(6));
        assert_eq!(inserted_newline("", "\n"), Some(0));
        assert_eq!(inserted_newline("a\nb", "a\n\nb"), Some(2));
        assert_eq!(inserted_newline("ab", "a\tb"), None);
        assert_eq!(inserted_newline("ab", "ab\nc"), None);
        assert_eq!(inserted_newline("ab", "b\n"), None);
    }

    #[test]
    fn enter_follows_the_setting() {
        use EnterKey::{Newline, Send};
        assert!(enter_sends(Send, false, false));
        assert!(!enter_sends(Send, true, false));
        assert!(!enter_sends(Newline, false, false));
        assert!(enter_sends(Newline, false, true));
        assert!(enter_sends(Send, false, true));
    }

    #[test]
    fn filters_candidates_by_name() {
        let people = [
            Candidate {
                target: MentionTarget::All,
                name: "全員".into(),
            },
            Candidate {
                target: MentionTarget::User(mid(1)),
                name: "Taro".into(),
            },
            Candidate {
                target: MentionTarget::User(mid(2)),
                name: "はなこ".into(),
            },
        ];
        let names = |query, limit| -> Vec<&str> {
            filter_candidates(&people, query, limit)
                .into_iter()
                .map(|c| c.name.as_str())
                .collect()
        };
        assert_eq!(names("", 8), ["全員", "Taro", "はなこ"]);
        assert_eq!(names("ta", 8), ["Taro"]);
        assert_eq!(names("AL", 8), ["全員"]);
        assert_eq!(names("はな", 8), ["はなこ"]);
        assert_eq!(names("", 2), ["全員", "Taro"]);
    }

    #[test]
    fn attachment_kinds_by_extension() {
        assert_eq!(
            AttachmentKind::of(Path::new("a/写真.JPG")),
            AttachmentKind::Image
        );
        assert_eq!(
            AttachmentKind::of(Path::new("clip.mp4")),
            AttachmentKind::Video
        );
        assert_eq!(
            AttachmentKind::of(Path::new("voice.m4a")),
            AttachmentKind::Audio
        );
        assert_eq!(AttachmentKind::of(Path::new("notes")), AttachmentKind::File);
        assert_eq!(
            AttachmentKind::of(Path::new("doc.pdf")),
            AttachmentKind::File
        );
    }
}
