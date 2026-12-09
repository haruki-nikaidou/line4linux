//! Japanese text for chat-list rows and timeline rows: message previews, times and dates
//! (ui-oklch.md §6).

use chrono::{DateTime, Datelike as _, Local, NaiveDate, TimeZone as _, Timelike as _};
use line_core::{
    ContentType, E2eeState, Message, MessagePreview, Timestamp, objects::content::keys,
};

use crate::strings;

/// Weekday names, Sunday first, for `M/d(曜)`.
const WEEKDAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

/// The one-line preview of the last message in a chat.
pub fn preview(message: &MessagePreview) -> String {
    if message.unsent {
        return strings::PREVIEW_UNSENT.to_owned();
    }
    if matches!(message.e2ee, E2eeState::CannotDecrypt { .. }) {
        return strings::UNDECRYPTABLE.to_owned();
    }
    body(
        message.content_type,
        message.text.as_ref().map(|text| text.expose().as_str()),
    )
}

/// One line for a loaded message (reply bar, quotes): its text; for a Flex, rich or HTML
/// message its alternative text, else the first line of its parsed content.
pub fn message_body(message: &Message) -> String {
    if let Some(text) = &message.text {
        return body(message.content_type, Some(text.expose()));
    }
    if !matches!(
        message.content_type,
        ContentType::Flex | ContentType::Rich | ContentType::Html
    ) {
        return body(message.content_type, None);
    }
    match (message.metadata.get(keys::ALT_TEXT), &message.rich) {
        (Some(alt), _) => body(message.content_type, Some(alt)),
        (None, Some(rich)) => body(message.content_type, Some(rich.expose().text().as_str())),
        (None, None) => body(message.content_type, None),
    }
}

/// One line for a message: the first line of its text, or a label for other kinds. Flex,
/// rich and HTML messages carry their alternative text as `text`.
pub fn body(content_type: ContentType, text: Option<&str>) -> String {
    let first_line = |text: &str| text.lines().next().unwrap_or_default().to_owned();
    let label = match content_type {
        ContentType::Text => {
            return text.map_or_else(|| strings::UNDECRYPTABLE.to_owned(), first_line);
        }
        ContentType::ChatEvent => {
            return text.map_or_else(|| strings::PREVIEW_SYSTEM.to_owned(), first_line);
        }
        ContentType::Flex | ContentType::Rich | ContentType::Html => {
            return text.map_or_else(|| strings::PREVIEW_OTHER.to_owned(), first_line);
        }
        ContentType::Image | ContentType::ExtImage => strings::PREVIEW_IMAGE,
        ContentType::Video => strings::PREVIEW_VIDEO,
        ContentType::Audio => strings::PREVIEW_AUDIO,
        ContentType::Sticker => strings::PREVIEW_STICKER,
        ContentType::File | ContentType::Pdf => strings::PREVIEW_FILE,
        ContentType::Location => strings::PREVIEW_LOCATION,
        ContentType::Contact => strings::PREVIEW_CONTACT,
        ContentType::Call => strings::PREVIEW_CALL,
        _ => strings::PREVIEW_OTHER,
    };
    label.to_owned()
}

fn local(at: Timestamp) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(at.millis()).single()
}

/// The local calendar day of `at`.
pub fn day(at: Timestamp) -> Option<NaiveDate> {
    local(at).map(|at| at.date_naive())
}

/// The time of day: `午前 9:05`.
pub fn clock(at: Timestamp) -> String {
    local(at).map(clock_of).unwrap_or_default()
}

fn clock_of(at: DateTime<Local>) -> String {
    let (pm, hour) = at.hour12();
    let half = if pm { strings::PM } else { strings::AM };
    format!("{half} {hour}:{:02}", at.minute())
}

/// The time label of a chat row or search hit, relative to `now`: `午前 9:05` today, `昨日`,
/// `12/8(火)` in the same year, `2025/12/08` before that.
pub fn time_label(at: Timestamp, now: DateTime<Local>) -> String {
    let Some(at) = local(at) else {
        return String::new();
    };
    let (day, today) = (at.date_naive(), now.date_naive());
    if day == today {
        clock_of(at)
    } else if today.pred_opt() == Some(day) {
        strings::YESTERDAY.to_owned()
    } else if day.year() == today.year() {
        format!("{}/{}({})", day.month(), day.day(), weekday(day))
    } else {
        format!("{}/{:02}/{:02}", day.year(), day.month(), day.day())
    }
}

/// The date separator of a timeline: `今日`, `昨日`, `12/8(火)` in the same year,
/// `2025/12/08(月)` before that.
pub fn date_separator(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        strings::TODAY.to_owned()
    } else if today.pred_opt() == Some(day) {
        strings::YESTERDAY.to_owned()
    } else if day.year() == today.year() {
        format!("{}/{}({})", day.month(), day.day(), weekday(day))
    } else {
        format!(
            "{}/{:02}/{:02}({})",
            day.year(),
            day.month(),
            day.day(),
            weekday(day)
        )
    }
}

/// A call or media duration: `2:05`, `1:02:03`.
pub fn duration(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A file size: `850 B`, `12 KB`, `3.4 MB`, `1.2 GB` (powers of 1024).
pub fn file_size(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if size < 10.0 {
        format!("{size:.1} {}", UNITS[unit])
    } else {
        format!("{size:.0} {}", UNITS[unit])
    }
}

fn weekday(day: NaiveDate) -> &'static str {
    WEEKDAYS[day.weekday().num_days_from_sunday() as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn local(s: &str) -> DateTime<Local> {
        let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        Local.from_local_datetime(&naive).single().unwrap()
    }

    fn label(at: &str, now: &str) -> String {
        time_label(
            Timestamp::from_millis(local(at).timestamp_millis()),
            local(now),
        )
    }

    #[test]
    fn time_labels_follow_japanese_conventions() {
        assert_eq!(label("2026-12-08 09:05", "2026-12-08 18:00"), "午前 9:05");
        assert_eq!(label("2026-12-08 12:30", "2026-12-08 18:00"), "午後 12:30");
        assert_eq!(label("2026-12-07 23:59", "2026-12-08 00:01"), "昨日");
        assert_eq!(label("2026-12-01 10:00", "2026-12-08 10:00"), "12/1(火)");
        assert_eq!(label("2025-03-04 10:00", "2026-12-08 10:00"), "2025/03/04");
    }

    #[test]
    fn date_separators_and_durations() {
        let day = |s: &str| local(&format!("{s} 12:00")).date_naive();
        let today = day("2026-12-08");
        assert_eq!(date_separator(day("2026-12-08"), today), "今日");
        assert_eq!(date_separator(day("2026-12-07"), today), "昨日");
        assert_eq!(date_separator(day("2026-12-01"), today), "12/1(火)");
        assert_eq!(date_separator(day("2025-03-04"), today), "2025/03/04(火)");
        assert_eq!(duration(125_000), "2:05");
        assert_eq!(duration(3_723_000), "1:02:03");
        assert_eq!(file_size(850), "850 B");
        assert_eq!(file_size(12 * 1024), "12 KB");
        assert_eq!(file_size(1_468_006), "1.4 MB");
        assert_eq!(
            clock(Timestamp::from_millis(
                local("2026-12-08 21:18").timestamp_millis()
            )),
            "午後 9:18"
        );
    }

    #[test]
    fn previews_name_what_cannot_be_shown() {
        let preview_of = |content_type, text: Option<&str>, e2ee| {
            preview(&MessagePreview {
                id: line_core::MessageId::new(1).unwrap(),
                from: line_core::Mid::parse("u0123456789abcdef0123456789abcdef").unwrap(),
                at: Timestamp::from_millis(0),
                content_type,
                text: text.map(|t| line_core::Redacted::new(t.to_owned())),
                e2ee,
                unsent: false,
            })
        };
        let undecryptable = E2eeState::CannotDecrypt {
            reason: line_core::DecryptFailure::MissingKey,
        };
        assert_eq!(
            preview_of(ContentType::Text, None, undecryptable),
            strings::UNDECRYPTABLE
        );
        assert_eq!(
            preview_of(ContentType::Text, Some("一行目\n二行目"), E2eeState::Plain),
            "一行目"
        );
        assert_eq!(
            preview_of(ContentType::Sticker, None, E2eeState::Plain),
            strings::PREVIEW_STICKER
        );
        assert_eq!(
            preview_of(ContentType::Flex, None, E2eeState::Plain),
            strings::PREVIEW_OTHER
        );
        assert_eq!(
            preview_of(ContentType::Flex, Some("お知らせ\n詳細"), E2eeState::Plain),
            "お知らせ"
        );
        assert_eq!(
            preview_of(ContentType::Payment, Some("送金"), E2eeState::Plain),
            strings::PREVIEW_OTHER
        );
    }
}
