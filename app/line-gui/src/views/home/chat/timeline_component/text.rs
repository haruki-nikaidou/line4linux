//! Spans inside a message text: web links (opened in the system browser, webview.md §3.1) and
//! mentions (`MENTION` metadata, UTF-16 offsets converted to byte ranges).

use std::ops::Range;

/// A styled part of a message text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    /// A web link; the URL is the text in the range.
    Link,
    /// A mention; `of_me` when it names us or everyone.
    Mention {
        /// Mentions us (or `@All`).
        of_me: bool,
    },
}

/// Whether `c` ends a URL: whitespace, any non-ASCII character (Japanese text and full-width
/// punctuation usually follow a link directly; real links are percent-encoded ASCII) and
/// ASCII delimiters.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || !c.is_ascii() || matches!(c, '<' | '>' | '"' | '\'')
}

/// Byte ranges of the `http://` and `https://` links in `text`. Trailing ASCII punctuation
/// (`.,:;!?)]`) is left out, as in prose it ends the sentence, not the URL.
pub fn find_links(text: &str) -> Vec<Range<usize>> {
    let mut links = Vec::new();
    let mut from = 0;
    while let Some(found) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| {
            text[from..]
                .find(scheme)
                .map(|at| (from + at, scheme.len()))
        })
        .min()
    {
        let (start, scheme_len) = found;
        let mut end = text[start..]
            .char_indices()
            .find(|(_, c)| ends_url(*c))
            .map_or(text.len(), |(at, _)| start + at);
        while end > start + scheme_len
            && text[..end].ends_with(['.', ',', ':', ';', '!', '?', ')', ']'])
        {
            end -= 1;
        }
        if end > start + scheme_len {
            links.push(start..end);
        }
        from = end.max(start + scheme_len);
    }
    links
}

/// `spans` sorted by start with empty ones and overlaps dropped (the earlier span wins), as
/// gpui's text highlights must be disjoint.
pub fn disjoint<T>(mut spans: Vec<(Range<usize>, T)>) -> Vec<(Range<usize>, T)> {
    spans.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out: Vec<(Range<usize>, T)> = Vec::with_capacity(spans.len());
    for (range, span) in spans {
        if range.start < range.end && out.last().is_none_or(|(last, _)| last.end <= range.start) {
            out.push((range, span));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(text: &str) -> Vec<&str> {
        find_links(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn finds_links_in_japanese_prose() {
        assert_eq!(
            links("地図はこちら https://example.com/map?a=1&b=2 です"),
            ["https://example.com/map?a=1&b=2"]
        );
        assert_eq!(
            links("詳細（https://example.com/a）を見てね。http://example.org."),
            ["https://example.com/a", "http://example.org"]
        );
        assert_eq!(
            links("「https://example.com/x」、https://example.com/y。"),
            ["https://example.com/x", "https://example.com/y"]
        );
        assert!(links("https:// だけ").is_empty());
        assert_eq!(
            links("地図https://example.com/mapです"),
            ["https://example.com/map"]
        );
        assert!(links("リンクなし").is_empty());
    }

    #[test]
    fn overlapping_spans_keep_the_first() {
        let spans = disjoint(vec![
            (5..10, Span::Link),
            (0..3, Span::Mention { of_me: true }),
            (8..12, Span::Mention { of_me: false }),
            (4..4, Span::Link),
        ]);
        assert_eq!(
            spans,
            [(0..3, Span::Mention { of_me: true }), (5..10, Span::Link)]
        );
    }
}
