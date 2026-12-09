//! Text extraction from `HTML_CONTENT` (`webview.md` §1.4, §4 rule 6: HTML is never
//! executed, only converted to text). A single linear pass, no DOM: tags are dropped, block
//! tags and `<br>` break lines, the content of non-text elements (`script`, `style`, `head`,
//! …) and comments is skipped, and character references are decoded. Runs of whitespace
//! collapse to one space and empty lines are dropped.

/// Elements whose content is never shown.
const SKIPPED: [&str; 10] = [
    "script", "style", "head", "title", "template", "noscript", "iframe", "object", "svg", "math",
];

/// Elements that start or end a line.
const BREAKS: [&str; 26] = [
    "br",
    "p",
    "div",
    "li",
    "tr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "table",
    "blockquote",
    "pre",
    "hr",
    "section",
    "article",
    "header",
    "footer",
    "address",
    "figcaption",
];

/// The text of `html`, lines separated by `\n`.
pub(super) fn text(html: &str) -> String {
    let mut raw = String::with_capacity(html.len().min(4096));
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        match c {
            '<' => rest = tag(rest, &mut raw),
            '&' => {
                let (decoded, len) = reference(rest).unwrap_or(('&', 1));
                raw.push(decoded);
                rest = &rest[len..];
            }
            c => {
                raw.push(if c.is_whitespace() { ' ' } else { c });
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    let mut out = String::with_capacity(raw.len());
    for line in raw.split('\n') {
        let mut words = line.split_whitespace().peekable();
        if words.peek().is_none() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        for (i, word) in words.enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// Consumes the markup at the start of `rest` (which starts with `<`) and returns what
/// follows it. A `<` that does not start a tag is text.
fn tag<'a>(rest: &'a str, out: &mut String) -> &'a str {
    if let Some(after) = rest.strip_prefix("<!--") {
        return after.find("-->").map_or("", |end| &after[end + 3..]);
    }
    let starts_tag = rest[1..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
    if !starts_tag {
        out.push('<');
        return &rest[1..];
    }
    let Some(end) = tag_end(rest) else {
        // An unclosed tag swallows the rest, as in a browser.
        return "";
    };
    let inner = &rest[1..end];
    let after = &rest[end + 1..];
    let closing = inner.starts_with('/');
    let name_start = usize::from(closing);
    let name_len = inner[name_start..]
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(inner.len() - name_start);
    let name = &inner[name_start..name_start + name_len];
    let is = |list: &[&str]| list.iter().any(|tag| tag.eq_ignore_ascii_case(name));
    if !closing && !inner.ends_with('/') && is(&SKIPPED) {
        return skip_element(after, name);
    }
    if is(&BREAKS) {
        out.push('\n');
    }
    after
}

/// The byte offset of the `>` that ends the tag at the start of `rest`, outside quotes.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in rest.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// What follows the closing tag of `name` (ASCII case-insensitive); nothing when it is
/// missing.
fn skip_element<'a>(rest: &'a str, name: &str) -> &'a str {
    let bytes = rest.as_bytes();
    let mut from = 0;
    while let Some(at) = rest[from..].find("</") {
        let start = from + at + 2;
        let end = start + name.len();
        if bytes
            .get(start..end)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name.as_bytes()))
            && !bytes.get(end).is_some_and(u8::is_ascii_alphanumeric)
        {
            return rest[end..]
                .find('>')
                .map_or("", |close| &rest[end + close + 1..]);
        }
        from = start;
    }
    ""
}

/// The character reference at the start of `rest` (which starts with `&`) and its length:
/// numeric references and the few named ones that matter for text.
fn reference(rest: &str) -> Option<(char, usize)> {
    let (semi, _) = rest[1..].char_indices().take(12).find(|(_, c)| *c == ';')?;
    let name = &rest[1..1 + semi];
    let c = match name.strip_prefix('#') {
        Some(number) => {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            match char::from_u32(code) {
                Some(c) if !c.is_control() || c == '\n' => c,
                _ => char::REPLACEMENT_CHARACTER,
            }
        }
        None => match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => ' ',
            _ => return None,
        },
    };
    Some((c, semi + 2))
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn markup_is_dropped_and_lines_kept() {
        assert_eq!(text("a<b>b</b>c<br/>d<P>e</p>"), "abc\nd\ne");
        assert_eq!(text("1 < 2 &amp;&amp; 3 > 2"), "1 < 2 && 3 > 2");
        assert_eq!(
            text("&#x3042;&#12354;&unknown; &#0;&#x110000;"),
            "ああ&unknown; \u{fffd}\u{fffd}"
        );
        assert_eq!(text("x<!-- <p>hidden</p> -->y<!-- unclosed"), "xy");
        assert_eq!(text(r#"<a title="a > b">link</a>"#), "link");
        assert_eq!(text("<SCRIPT>a</scripts></Script >b<style/>c"), "bc");
        assert_eq!(text("<script>never closed"), "");
        assert_eq!(text("ok<img src=x onerror=alert(1)"), "ok");
    }
}
