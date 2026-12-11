//! Deterministic synthetic fixtures for the demo backend.
//!
//! Everything is generated from a seed by [`Rng`]: names are invented nicknames, texts are
//! invented Japanese demo phrases, mids/ids/object ids are random hex. No real person,
//! number or chat is involved (AGENTS.md hard rule 3).

use std::collections::BTreeMap;

use line_core::{
    Chat, ChatId, ClientMsgId, Contact, ContactRelation, ContactStatus, ContentMetadata,
    ContentType, DecryptFailure, E2eeState, EmojiPackage, GroupExtra, Mention, MentionTarget,
    Message, MessageId, Mid, OutboxEntry, Outgoing, OutgoingContent, PickerCatalog,
    PlaintextConsent, PredefinedReaction, Profile, Reaction, ReactionKind, ReadMarker, Redacted,
    RelatedMessage, RelationType, SealVersion, SendFailure, SendState, Sticker, StickerKind,
    StickerPackage, Timestamp, objects::content::keys,
};
use uuid::Uuid;

use crate::rich::fixtures as rich;

/// 2026-12-01T00:00:00+09:00: fixture history ends shortly before this instant.
pub(crate) const DEMO_EPOCH_MS: i64 = 1_796_050_800_000;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

/// Our display name in the demo.
pub(crate) const ME_NAME: &str = "デモユーザー";

const NICKNAMES: [&str; 12] = [
    "みかん",
    "こぐま",
    "ほしぞら",
    "ぺんぎん",
    "たんぽぽ",
    "くじら",
    "もみじ",
    "つばめ",
    "しろくま",
    "さくらんぼ",
    "かえで",
    "あおば",
];

const GROUP_NAMES: [&str; 6] = [
    "週末ハイキング部",
    "読書会",
    "料理クラブ",
    "ボードゲーム会",
    "デモ開発チーム",
    "朝ランの会",
];

const STATUS_MESSAGES: [&str; 6] = [
    "のんびりしています",
    "散歩が好き",
    "今週はいそがしい",
    "☕️",
    "旅行中",
    "デモ用のステータスです",
];

/// Invented demo phrases (also used for live incoming messages).
pub(crate) const TEXTS: [&str; 26] = [
    "おはようございます！",
    "今日もよろしくお願いします",
    "了解です👍",
    "ありがとう！助かりました",
    "週末の予定どうする？",
    "駅前のカフェで集合でどうかな",
    "資料を共有フォルダに置きました",
    "少し遅れます、すみません🙏",
    "おつかれさまでした",
    "いいですね！",
    "明日は雨みたいだね",
    "写真ありがとう、よく撮れてる",
    "そのお店気になってた",
    "来週の水曜日は空いてますか？",
    "了解、また連絡します",
    "なるほど、確認してみます",
    "お昼なに食べた？",
    "新しいボードゲーム買ったよ",
    "今から出発します",
    "到着しました",
    "楽しかったね、またやろう",
    "デモ用のメッセージです。スクロールの確認に使ってください。",
    "長めのメッセージの例です。折り返しや行間の表示を確認するために、少しだけ長い文章にしています。句読点、絵文字🌸、英数字 ABC 123 も混ぜています。",
    "明日の会議は10時からです",
    "ハイキングのコース、地図を送ります",
    "レシピのメモを貼っておきます\n- たまご 2個\n- さとう 大さじ1\n- しお 少々",
];

const FILE_NAMES: [&str; 4] = [
    "議事録_デモ.pdf",
    "旅行のしおり.docx",
    "見積もり_サンプル.xlsx",
    "メモ.txt",
];

/// Invented sticker package names; the last one is animated.
const STICKER_PACKAGES: [&str; 3] = [
    "デモスタンプ ねこ",
    "デモスタンプ いぬ",
    "デモスタンプ 動く",
];

/// Stickers per demo package.
const STICKERS_PER_PACKAGE: usize = 8;

/// Invented emoji product names.
const EMOJI_PACKAGES: [&str; 2] = ["デモ絵文字 かお", "デモ絵文字 しるし"];

/// Emoji per demo product.
const EMOJIS_PER_PACKAGE: usize = 16;

/// SplitMix64 (Steele, Lea and Flood, "Fast splittable pseudorandom number generators",
/// OOPSLA 2014), written from the published algorithm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform-enough value in `0..n` (`n > 0`).
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Value in `lo..hi` (`lo < hi`).
    pub(crate) fn between(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below(hi.abs_diff(lo)) as i64
    }

    pub(crate) fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    pub(crate) fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            items.swap(i, j);
        }
    }

    pub(crate) fn hex(&mut self, digits: usize) -> String {
        let mut out = String::with_capacity(digits + 16);
        while out.len() < digits {
            out.push_str(&format!("{:016x}", self.next_u64()));
        }
        out.truncate(digits);
        out
    }

    pub(crate) fn mid(&mut self, prefix: char) -> Mid {
        Mid::parse(&format!("{prefix}{}", self.hex(32))).expect("prefix + 32 lowercase hex")
    }

    pub(crate) fn client_msg_id(&mut self) -> ClientMsgId {
        let uuid = uuid::Builder::from_random_bytes(
            (u128::from(self.next_u64()) << 64 | u128::from(self.next_u64())).to_be_bytes(),
        )
        .into_uuid();
        ClientMsgId::from_uuid(uuid)
    }
}

/// What a generated message holds.
#[derive(Debug, Clone)]
pub(crate) enum Content {
    Text(String),
    Mention(String, Vec<Mention>),
    Sticon(String),
    Sticker {
        animated: bool,
    },
    Image,
    Video,
    Audio,
    File(&'static str),
    Undecryptable(DecryptFailure),
    /// A system message (`CHATEVENT`) with its text.
    ChatEvent(String),
    /// A call record of `duration_ms`.
    Call {
        duration_ms: u64,
    },
    /// A receive-only kind shown from its metadata: Flex, rich, HTML, or a kind the GUI
    /// cannot show. The engine parses its rich content ([`crate::rich::parse`]).
    Metadata(ContentType, Vec<(&'static str, String)>),
}

/// Who, where and when of a generated message.
#[derive(Debug, Clone)]
pub(crate) struct Envelope {
    pub(crate) id: MessageId,
    pub(crate) chat: ChatId,
    pub(crate) from: Mid,
    pub(crate) to: Mid,
    pub(crate) at: Timestamp,
    pub(crate) e2ee: E2eeState,
}

/// Builds a message with synthetic metadata for `content`.
pub(crate) fn build_message(rng: &mut Rng, envelope: Envelope, content: Content) -> Message {
    let Envelope {
        id,
        chat,
        from,
        to,
        at,
        e2ee,
    } = envelope;
    let mut metadata = ContentMetadata::new();
    let (content_type, text, e2ee) = match content {
        Content::Text(text) => (ContentType::Text, Some(text), e2ee),
        Content::Mention(text, mentions) => {
            metadata.set_mentions(&mentions);
            (ContentType::Text, Some(text), e2ee)
        }
        Content::Sticon(text) => {
            let resources: Vec<_> = text
                .encode_utf16()
                .enumerate()
                .filter(|(_, unit)| *unit == u16::from(b'$'))
                .map(|(i, _)| {
                    serde_json::json!({
                        "S": i, "E": i + 1,
                        "productId": rng.hex(24), "sticonId": format!("{:03}", rng.below(40) + 1),
                        "version": 1, "resourceType": "STATIC",
                    })
                })
                .collect();
            let replace = serde_json::json!({ "sticon": { "resources": resources } });
            metadata.insert(keys::REPLACE, replace.to_string());
            (ContentType::Text, Some(text), e2ee)
        }
        Content::Sticker { animated } => {
            metadata.set_sticker(&Sticker {
                package_id: rng.between(1_000, 99_999).to_string(),
                sticker_id: rng.between(100_000, 9_999_999).to_string(),
                version: Some("1".into()),
                text: Some("[スタンプ]".into()),
                option: animated.then(|| "A".into()),
                hash: None,
            });
            (ContentType::Sticker, None, e2ee)
        }
        Content::Image => {
            metadata.insert(keys::OID, rng.hex(32));
            (ContentType::Image, None, e2ee)
        }
        Content::Video => {
            metadata.insert(keys::OID, rng.hex(32));
            metadata.insert(keys::DURATION, rng.between(3_000, 60_000).to_string());
            (ContentType::Video, None, e2ee)
        }
        Content::Audio => {
            metadata.insert(keys::OID, rng.hex(32));
            metadata.insert(keys::DURATION, rng.between(1_000, 30_000).to_string());
            (ContentType::Audio, None, e2ee)
        }
        Content::File(name) => {
            metadata.insert(keys::OID, rng.hex(32));
            metadata.insert(keys::FILE_NAME, name);
            metadata.insert(keys::FILE_SIZE, rng.between(10_000, 5_000_000).to_string());
            (ContentType::File, None, e2ee)
        }
        Content::Undecryptable(reason) => {
            (ContentType::Text, None, E2eeState::CannotDecrypt { reason })
        }
        // System messages, call records and receive-only kinds are not sealed.
        Content::ChatEvent(text) => (ContentType::ChatEvent, Some(text), E2eeState::Plain),
        Content::Call { duration_ms } => {
            metadata.insert(keys::DURATION, duration_ms.to_string());
            (ContentType::Call, None, E2eeState::Plain)
        }
        Content::Metadata(content_type, entries) => {
            for (key, value) in entries {
                metadata.insert(key, value);
            }
            (content_type, None, E2eeState::Plain)
        }
    };
    let rich = crate::rich::parse(content_type, &metadata)
        .ok()
        .map(Redacted::new);
    Message {
        id,
        chat,
        from,
        to,
        created_at: at,
        content_type,
        text: text.map(Redacted::new),
        metadata,
        rich,
        related: None,
        reactions: Vec::new(),
        read_count: None,
        e2ee,
        unsent: false,
        client_msg_id: None,
    }
}

/// A mention of `name` (`@name …`) as `Content`.
pub(crate) fn mention(name: &str, target: MentionTarget, rest: &str) -> Content {
    let text = format!("@{name} {rest}");
    let mention = Mention::from_byte_range(&text, 0..1 + name.len(), target)
        .expect("range on char boundaries");
    Content::Mention(text, vec![mention])
}

/// The demo's synthetic world, generated from a seed.
///
/// `Fixtures::generate(seed)` is a pure function: the same seed always yields equal
/// fixtures, different seeds yield different mids, names, texts and timelines. The shape is
/// fixed: five 1:1 chats, two groups and one room; the first 1:1 chat has 120+ messages
/// (several history pages) and ends with one message of every MVP content kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixtures {
    /// Our profile.
    pub me: Profile,
    /// Contacts (eight).
    pub contacts: Vec<Contact>,
    /// Groups and rooms.
    pub chats: Vec<Chat>,
    /// Letter Sealing capability per chat (absent = not probed yet).
    pub sealable: BTreeMap<ChatId, bool>,
    /// Plaintext answers already given.
    pub consent: BTreeMap<ChatId, PlaintextConsent>,
    /// Every message, each chat in ascending time order.
    pub messages: Vec<Message>,
    /// Read markers of every member, including ours.
    pub read_markers: Vec<ReadMarker>,
    /// Outbox entries left over (one failed, one waiting for plaintext consent).
    pub outbox: Vec<OutboxEntry>,
    /// The sticker packages and emoji products offered to the composer.
    pub picker: PickerCatalog,
}

struct ChatPlan {
    chat: ChatId,
    others: Vec<Mid>,
    count: usize,
    e2ee: E2eeState,
    /// Mostly (animated) stickers, to scroll through many of them.
    stickers: bool,
}

struct Builder {
    rng: Rng,
    me: Mid,
    next_id: i64,
    messages: Vec<Message>,
    markers: Vec<ReadMarker>,
}

impl Builder {
    fn id(&mut self) -> MessageId {
        self.next_id += 1;
        MessageId::new(self.next_id).expect("positive id")
    }

    fn times(&mut self, count: usize) -> Vec<Timestamp> {
        let mut t = DEMO_EPOCH_MS - self.rng.between(5, 240) * MINUTE;
        let mut times = Vec::with_capacity(count);
        for _ in 0..count {
            times.push(Timestamp::from_millis(t));
            t -= self.rng.between(2, 240) * MINUTE;
        }
        times.reverse();
        times
    }

    fn filler(&mut self, plan: &ChatPlan, names: &BTreeMap<Mid, String>) -> Content {
        let group = plan.others.len() > 1;
        if plan.stickers && self.rng.chance(85) {
            return Content::Sticker {
                animated: self.rng.chance(75),
            };
        }
        match self.rng.below(100) {
            0..=69 => Content::Text((*self.rng.pick(&TEXTS)).to_owned()),
            70..=79 => Content::Sticker {
                animated: self.rng.chance(30),
            },
            80..=82 => Content::Sticon("ありがとう$".into()),
            83..=88 => Content::Image,
            89..=90 => Content::Video,
            91..=92 => Content::Audio,
            93..=94 => Content::File(self.rng.pick(&FILE_NAMES)),
            _ if group => {
                let who = self.rng.pick(&plan.others).clone();
                mention(&names[&who], MentionTarget::User(who), "これ見てもらえる？")
            }
            _ => Content::Text((*self.rng.pick(&TEXTS)).to_owned()),
        }
    }

    /// Generates a chat's messages; `tail` is appended after the filler (showcase).
    fn chat(
        &mut self,
        plan: &ChatPlan,
        names: &BTreeMap<Mid, String>,
        tail: Vec<(Mid, Content)>,
    ) -> Vec<MessageId> {
        let group = plan.others.len() > 1;
        let times = self.times(plan.count + tail.len());
        let mut ids = Vec::with_capacity(times.len());
        let mut tail = tail.into_iter();
        for (i, at) in times.into_iter().enumerate() {
            let (from, content) = if i < plan.count {
                let from = if self.rng.chance(35) {
                    self.me.clone()
                } else {
                    self.rng.pick(&plan.others).clone()
                };
                let content = self.filler(plan, names);
                (from, content)
            } else {
                tail.next().expect("one tail item per remaining time")
            };
            let to = if group || from == self.me {
                plan.chat.mid().clone()
            } else {
                self.me.clone()
            };
            let e2ee = match plan.e2ee {
                E2eeState::Sealed(_) if self.rng.chance(10) => E2eeState::Sealed(SealVersion::V1),
                other => other,
            };
            let id = self.id();
            let envelope = Envelope {
                id,
                chat: plan.chat.clone(),
                from: from.clone(),
                to,
                at,
                e2ee,
            };
            let mut message = build_message(&mut self.rng, envelope, content);
            // Some older photos and files have expired on LINE's servers.
            if i < plan.count
                && matches!(message.content_type, ContentType::Image | ContentType::File)
                && self.rng.chance(25)
            {
                let expires = at.millis() + DAY;
                message
                    .metadata
                    .insert(keys::FILE_EXPIRE_TIMESTAMP, expires.to_string());
            }
            if i < plan.count && self.rng.chance(8) {
                let mut members = plan.others.clone();
                members.push(self.me.clone());
                let actor = self.rng.pick(&members).clone();
                if actor != from {
                    message.reactions.push(Reaction {
                        from: actor,
                        at: Timestamp::from_millis(at.millis() + self.rng.between(1, 30) * MINUTE),
                        kind: ReactionKind::Predefined(*self.rng.pick(&REACTIONS)),
                    });
                }
            }
            ids.push(id);
            self.messages.push(message);
        }
        ids
    }

    fn marker(&mut self, chat: &ChatId, reader: &Mid, up_to: MessageId) {
        self.markers.push(ReadMarker {
            chat: chat.clone(),
            reader: reader.clone(),
            up_to,
        });
    }

    fn message_mut(&mut self, id: MessageId) -> &mut Message {
        self.messages
            .iter_mut()
            .find(|m| m.id == id)
            .expect("generated id")
    }
}

const REACTIONS: [PredefinedReaction; 6] = [
    PredefinedReaction::Nice,
    PredefinedReaction::Love,
    PredefinedReaction::Fun,
    PredefinedReaction::Amazing,
    PredefinedReaction::Sad,
    PredefinedReaction::Omg,
];

impl Fixtures {
    /// Generates the fixtures for `seed`.
    pub fn generate(seed: u64) -> Fixtures {
        let mut rng = Rng::new(seed);
        let me = Profile {
            mid: rng.mid('u'),
            display_name: ME_NAME.into(),
            status_message: Some("line4linux のデモです".into()),
            picture_path: Some(format!("/demo/{}", rng.hex(16))),
            region_code: None,
        };

        let mut nicknames = NICKNAMES;
        rng.shuffle(&mut nicknames);
        let contacts: Vec<Contact> = nicknames[..8]
            .iter()
            .enumerate()
            .map(|(i, name)| Contact {
                mid: rng.mid('u'),
                display_name: (*name).to_owned(),
                display_name_override: (i == 3).then(|| format!("{name}（サークル）")),
                status_message: rng
                    .chance(60)
                    .then(|| (*rng.pick(&STATUS_MESSAGES)).to_owned()),
                picture_path: rng.chance(70).then(|| format!("/demo/{}", rng.hex(16))),
                status: ContactStatus::Friend,
                relation: Some(ContactRelation::Both),
                favorite: i == 0,
            })
            .collect();
        let names: BTreeMap<Mid, String> = contacts
            .iter()
            .map(|c| (c.mid.clone(), c.name().to_owned()))
            .chain([(me.mid.clone(), me.display_name.clone())])
            .collect();
        let mid = |i: usize| contacts[i].mid.clone();

        let mut group_names = GROUP_NAMES;
        rng.shuffle(&mut group_names);
        let (group_a, group_b, room) = (rng.mid('c'), rng.mid('c'), rng.mid('r'));
        let group_chat = |id: &Mid, name: String, members: &[Mid], rng: &mut Rng| Chat {
            id: ChatId::new(id.clone()).expect("group or room mid"),
            name,
            picture_path: rng.chance(50).then(|| format!("/demo/{}", rng.hex(16))),
            created_at: Some(Timestamp::from_millis(DEMO_EPOCH_MS - 60 * DAY)),
            notifications_disabled: false,
            favorite_at: None,
            group: Some(GroupExtra {
                creator: members.first().cloned(),
                members: members
                    .iter()
                    .map(|m| (m.clone(), Timestamp::from_millis(DEMO_EPOCH_MS - 60 * DAY)))
                    .collect(),
                ..GroupExtra::default()
            }),
        };
        let a_members = [mid(0), mid(1), mid(2), mid(5), me.mid.clone()];
        let b_members = [mid(3), mid(4), mid(6), mid(7), me.mid.clone()];
        let room_members = [mid(1), mid(6), me.mid.clone()];
        let mut chat_a = group_chat(&group_a, group_names[0].into(), &a_members, &mut rng);
        chat_a.favorite_at = Some(Timestamp::from_millis(DEMO_EPOCH_MS - 10 * DAY));
        let mut chat_b = group_chat(&group_b, group_names[1].into(), &b_members, &mut rng);
        chat_b.notifications_disabled = true;
        if let Some(extra) = chat_b.group.as_mut() {
            extra
                .invitees
                .insert(mid(5), Timestamp::from_millis(DEMO_EPOCH_MS - DAY));
        }
        let room_name = format!("{}、{}", names[&mid(1)], names[&mid(6)]);
        let mut chat_room = group_chat(&room, room_name, &room_members, &mut rng);
        if let Some(extra) = chat_room.group.as_mut() {
            extra.auto_name = true;
        }

        let peer = |i: usize| ChatId::new(mid(i)).expect("user mid");
        let sealed = E2eeState::Sealed(SealVersion::V2);
        let plans = [
            ChatPlan {
                chat: peer(0),
                others: vec![mid(0)],
                count: 110,
                e2ee: sealed,
                stickers: false,
            },
            ChatPlan {
                chat: peer(1),
                others: vec![mid(1)],
                count: 30,
                e2ee: sealed,
                stickers: false,
            },
            ChatPlan {
                chat: peer(2),
                others: vec![mid(2)],
                count: 12,
                e2ee: E2eeState::Plain,
                stickers: false,
            },
            ChatPlan {
                chat: peer(3),
                others: vec![mid(3)],
                count: 15,
                e2ee: E2eeState::Plain,
                stickers: false,
            },
            ChatPlan {
                chat: peer(4),
                others: vec![mid(4)],
                count: 20,
                e2ee: sealed,
                stickers: false,
            },
            ChatPlan {
                chat: chat_a.id.clone(),
                others: a_members[..4].to_vec(),
                count: 40,
                e2ee: sealed,
                stickers: false,
            },
            ChatPlan {
                chat: chat_b.id.clone(),
                others: b_members[..4].to_vec(),
                count: 25,
                e2ee: sealed,
                stickers: false,
            },
            ChatPlan {
                chat: chat_room.id.clone(),
                others: room_members[..2].to_vec(),
                // Sticker-heavy: scrolling it shows that decoded frames stay bounded.
                count: 60,
                e2ee: E2eeState::Plain,
                stickers: true,
            },
        ];

        let next_id = 600_000_000_000_000_000 + rng.below(1 << 40) as i64;
        let mut b = Builder {
            rng,
            me: me.mid.clone(),
            next_id,
            messages: Vec::new(),
            markers: Vec::new(),
        };

        // Showcase: one message of every MVP content kind at the end of the first chat.
        let (m0, me_mid) = (mid(0), me.mid.clone());
        let showcase = vec![
            (
                m0.clone(),
                Content::Text("おはよう！デモのトークへようこそ".into()),
            ),
            (me_mid.clone(), Content::Sticker { animated: true }),
            (m0.clone(), Content::Sticon("ありがとう$$".into())),
            (me_mid.clone(), Content::Image),
            (m0.clone(), Content::Video),
            (me_mid.clone(), Content::Audio),
            (m0.clone(), Content::File(FILE_NAMES[1])),
            (me_mid.clone(), Content::Text("これは返信の例です".into())),
            (
                m0.clone(),
                Content::Text("このメッセージは送信取消されました".into()),
            ),
            (
                me_mid.clone(),
                Content::Text("自分で送信取消したメッセージ".into()),
            ),
            (
                m0.clone(),
                Content::Text("リアクションをつけてみてね".into()),
            ),
            (me_mid.clone(), Content::Text("既読がつく例です".into())),
        ];
        let ids0 = b.chat(&plans[0], &names, showcase);
        let tail = &ids0[ids0.len() - 12..];
        b.message_mut(tail[7]).related = Some(RelatedMessage {
            id: tail[0],
            relation: RelationType::Reply,
        });
        // The greeting was edited after it was sent.
        let greeting = b.message_mut(tail[0]);
        let edited_at = greeting.created_at.millis() + 2 * MINUTE;
        greeting.metadata.insert(keys::EDITED, "true");
        greeting
            .metadata
            .insert(keys::UPDATED_TIME, edited_at.to_string());
        b.message_mut(tail[8]).unsent = true;
        b.message_mut(tail[9]).unsent = true;
        let (t10, t11) = (tail[10], tail[11]);
        let base = b.message_mut(t10).created_at.millis();
        b.message_mut(t10).reactions.push(Reaction {
            from: me_mid.clone(),
            at: Timestamp::from_millis(base + MINUTE),
            kind: ReactionKind::Predefined(PredefinedReaction::Love),
        });
        b.message_mut(t11).reactions.push(Reaction {
            from: m0.clone(),
            at: Timestamp::from_millis(base + 2 * MINUTE),
            kind: ReactionKind::Predefined(PredefinedReaction::Nice),
        });
        b.marker(&plans[0].chat, &m0, t11);
        b.marker(&plans[0].chat, &me_mid, t11);

        // Peer 1: a call record; the peer has not read our last two messages; we have three
        // unread.
        let ids1 = b.chat(
            &plans[1],
            &names,
            vec![
                (
                    mid(1),
                    Content::Call {
                        duration_ms: 125_000,
                    },
                ),
                (mid(1), Content::Text("あとで電話してもいい？".into())),
                (me_mid.clone(), Content::Text("いいよ".into())),
                (me_mid.clone(), Content::Text("20時以降なら大丈夫".into())),
                (mid(1), Content::Text("了解！".into())),
                (mid(1), Content::Sticker { animated: false }),
                (mid(1), Content::Text("じゃあまたあとで".into())),
            ],
        );
        let n = ids1.len();
        b.marker(&plans[1].chat, &mid(1), ids1[n - 6]);
        b.marker(&plans[1].chat, &me_mid, ids1[n - 4]);

        // Peers 2 and 3 cannot use Letter Sealing (plain); peer 4 has an undecryptable message.
        for (i, plan) in plans[2..5].iter().enumerate() {
            let other = plan.others[0].clone();
            let tail = if i == 2 {
                vec![
                    (
                        other.clone(),
                        Content::Undecryptable(DecryptFailure::MissingKey),
                    ),
                    (
                        other.clone(),
                        Content::Text("鍵が変わったかも、再送するね".into()),
                    ),
                ]
            } else {
                Vec::new()
            };
            let ids = b.chat(plan, &names, tail);
            let last = *ids.last().expect("messages");
            b.marker(&plan.chat, &other, last);
            b.marker(&plan.chat, &me_mid, last);
        }

        // Group A: mentions of us and of everyone, an undecryptable message, read counts.
        let ids_a = b.chat(
            &plans[5],
            &names,
            vec![
                (
                    mid(1),
                    mention(
                        ME_NAME,
                        MentionTarget::User(me_mid.clone()),
                        "確認お願いします！",
                    ),
                ),
                (
                    mid(2),
                    mention("All", MentionTarget::All, "明日の集合は9時です"),
                ),
                (mid(5), Content::Undecryptable(DecryptFailure::UnknownKeyId)),
                (
                    me_mid.clone(),
                    Content::Text("了解です、遅れないように行きます".into()),
                ),
                (mid(0), Content::Sticker { animated: false }),
                (mid(1), Content::Image),
            ],
        );
        let n = ids_a.len();
        for (k, member) in a_members[..4].iter().enumerate() {
            b.marker(&plans[5].chat, member, ids_a[n - 1 - k.min(2)]);
        }
        b.marker(&plans[5].chat, &me_mid, ids_a[n - 6]);
        let mine = ids_a[n - 3];
        for (k, member) in a_members[..3].iter().enumerate() {
            b.message_mut(mine).reactions.push(Reaction {
                from: member.clone(),
                at: Timestamp::from_millis(DEMO_EPOCH_MS - (10 - k as i64) * MINUTE),
                kind: ReactionKind::Predefined(REACTIONS[k]),
            });
        }

        // Group B (a system message, Flex, rich and HTML messages, a broken Flex message that
        // falls back to its alternative text, and a kind the GUI cannot show) and the room:
        // everything read except the last message.
        let receive_only = |content_type, entries: &[(&'static str, &str)]| {
            Content::Metadata(
                content_type,
                entries
                    .iter()
                    .map(|(key, value)| (*key, (*value).to_owned()))
                    .collect(),
            )
        };
        for (k, plan) in plans[6..].iter().enumerate() {
            let tail = if k == 0 {
                vec![
                    (
                        mid(3),
                        Content::ChatEvent(format!(
                            "{}がグループ名を「{}」に変更しました",
                            names[&mid(3)],
                            chat_b.name
                        )),
                    ),
                    (
                        mid(6),
                        receive_only(
                            ContentType::Flex,
                            &[
                                (keys::ALT_TEXT, "デモストアからのお知らせ"),
                                (keys::FLEX_JSON, rich::FLEX_BUBBLE),
                            ],
                        ),
                    ),
                    (
                        mid(6),
                        receive_only(
                            ContentType::Flex,
                            &[
                                (keys::ALT_TEXT, "セールと新商品のご案内"),
                                (keys::FLEX_JSON, rich::FLEX_CAROUSEL),
                            ],
                        ),
                    ),
                    (
                        mid(6),
                        receive_only(
                            ContentType::Flex,
                            &[
                                (keys::ALT_TEXT, "デモのお知らせ（Flex メッセージ）"),
                                (keys::FLEX_JSON, r#"{"type":"bubble","body":"#),
                            ],
                        ),
                    ),
                    (
                        mid(6),
                        receive_only(
                            ContentType::Rich,
                            &[
                                (keys::ALT_TEXT, "クーポンのご案内"),
                                (keys::MARKUP_JSON, rich::MARKUP),
                            ],
                        ),
                    ),
                    (
                        mid(6),
                        receive_only(ContentType::Html, &[(keys::HTML_CONTENT, rich::HTML)]),
                    ),
                    (
                        mid(6),
                        receive_only(ContentType::Payment, &[(keys::ALT_TEXT, "送金のお知らせ")]),
                    ),
                ]
            } else {
                Vec::new()
            };
            let ids = b.chat(plan, &names, tail);
            let n = ids.len();
            for member in &plan.others {
                let back = b.rng.below(4) as usize;
                b.marker(&plan.chat, member, ids[n - 1 - back.min(n - 1)]);
            }
            b.marker(&plan.chat, &me_mid, ids[n - 2]);
        }

        let sealable = BTreeMap::from([
            (plans[0].chat.clone(), true),
            (plans[1].chat.clone(), true),
            (plans[2].chat.clone(), false),
            (plans[3].chat.clone(), false),
            (plans[4].chat.clone(), true),
            (plans[5].chat.clone(), true),
            (plans[6].chat.clone(), true),
        ]);
        let consent = BTreeMap::from([(plans[3].chat.clone(), PlaintextConsent::Granted)]);

        let outbox_entry =
            |chat: &ChatId, text: &str, state, minutes: i64, rng: &mut Rng| OutboxEntry {
                outgoing: Outgoing {
                    client_msg_id: rng.client_msg_id(),
                    chat: chat.clone(),
                    content: OutgoingContent::Text {
                        text: Redacted::new(text.to_owned()),
                        mentions: Vec::new(),
                        sticons: Vec::new(),
                    },
                    reply_to: None,
                },
                queued_at: Timestamp::from_millis(DEMO_EPOCH_MS - minutes * MINUTE),
                state,
            };
        let outbox = vec![
            outbox_entry(
                &plans[1].chat,
                "電波が悪くて送れなかったメッセージ",
                SendState::Failed {
                    reason: SendFailure::Network,
                },
                5,
                &mut b.rng,
            ),
            outbox_entry(
                &plans[2].chat,
                "暗号化なしで送っても大丈夫？",
                SendState::AwaitingConsent,
                3,
                &mut b.rng,
            ),
        ];

        let last = STICKER_PACKAGES.len() - 1;
        let stickers = STICKER_PACKAGES
            .iter()
            .enumerate()
            .map(|(ix, name)| StickerPackage {
                package_id: b.rng.between(1_000, 99_999).to_string(),
                version: Some("1".into()),
                name: (*name).to_owned(),
                kind: if ix == last {
                    StickerKind::Animated
                } else {
                    StickerKind::Static
                },
                hash: None,
                stickers: (0..STICKERS_PER_PACKAGE)
                    .map(|_| b.rng.between(100_000, 9_999_999).to_string())
                    .collect(),
            })
            .collect();
        let emojis = EMOJI_PACKAGES
            .iter()
            .map(|name| EmojiPackage {
                product_id: b.rng.hex(24),
                version: Some(1),
                name: (*name).to_owned(),
                emojis: (1..=EMOJIS_PER_PACKAGE)
                    .map(|n| format!("{n:03}"))
                    .collect(),
            })
            .collect();

        Fixtures {
            me,
            contacts,
            chats: vec![chat_a, chat_b, chat_room],
            sealable,
            consent,
            messages: b.messages,
            read_markers: b.markers,
            outbox,
            picker: PickerCatalog {
                stickers,
                emojis,
                recent_used: Vec::new(),
                recent_received: Vec::new(),
            },
        }
    }

    /// One past the largest message id, where live messages continue.
    pub(crate) fn next_message_id(&self) -> i64 {
        self.messages.iter().map(|m| m.id.get()).max().unwrap_or(0) + 1
    }
}

/// The demo's keyring account id for `seed`.
pub(crate) fn account_uuid(seed: u64) -> Uuid {
    Uuid::from_u64_pair(seed, 0x6c69_6e65_3464_656d)
}
