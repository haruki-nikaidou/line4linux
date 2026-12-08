//! Japanese text for chat-list rows and timeline lines: message bodies and timestamps
//! (ui-oklch.md §6).

use chrono::{DateTime, Datelike as _, Local, NaiveDate, TimeZone as _, Timelike as _};
use line_core::{ContentType, MessagePreview, Redacted, Timestamp};

use crate::strings;

/// Weekday names, Sunday first, for `M/d(曜)`.
const WEEKDAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

/// The one-line preview of the last message in a chat.
pub fn preview(message: &MessagePreview) -> String {
    if message.unsent {
        return strings::PREVIEW_UNSENT.to_owned();
    }
    body(message.content_type, message.text.as_ref())
}

/// One line for a message: the first line of its text, or a label for other kinds.
pub fn body(content_type: ContentType, text: Option<&Redacted<String>>) -> String {
    let label = match content_type {
        ContentType::Text => {
            return text.map_or_else(
                || strings::UNDECRYPTABLE.to_owned(),
                |text| text.expose().lines().next().unwrap_or_default().to_owned(),
            );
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

/// The time of a timeline line: `午前 9:05` today, else the date label and the time.
pub fn stamp(at: Timestamp, now: DateTime<Local>) -> String {
    let Some(local) = Local.timestamp_millis_opt(at.millis()).single() else {
        return String::new();
    };
    if local.date_naive() == now.date_naive() {
        clock(local)
    } else {
        format!("{} {}", time_label(at, now), clock(local))
    }
}

fn clock(at: DateTime<Local>) -> String {
    let (pm, hour) = at.hour12();
    let half = if pm { strings::PM } else { strings::AM };
    format!("{half} {hour}:{:02}", at.minute())
}

/// The time label of a chat row, relative to `now`: `午前 9:05` today, `昨日`, `12/8(火)` in
/// the same year, `2025/12/08` before that.
pub fn time_label(at: Timestamp, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(at.millis()).single() else {
        return String::new();
    };
    let (day, today) = (at.date_naive(), now.date_naive());
    if day == today {
        clock(at)
    } else if today.pred_opt() == Some(day) {
        strings::YESTERDAY.to_owned()
    } else if day.year() == today.year() {
        format!("{}/{}({})", day.month(), day.day(), weekday(day))
    } else {
        format!("{}/{:02}/{:02}", day.year(), day.month(), day.day())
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
    fn timeline_stamps_add_the_time_to_older_dates() {
        let stamp_of = |at: &str, now: &str| {
            stamp(
                Timestamp::from_millis(local(at).timestamp_millis()),
                local(now),
            )
        };
        assert_eq!(
            stamp_of("2026-12-08 21:18", "2026-12-08 22:00"),
            "午後 9:18"
        );
        assert_eq!(
            stamp_of("2026-12-07 08:00", "2026-12-08 22:00"),
            "昨日 午前 8:00"
        );
    }
}
