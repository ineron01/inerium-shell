#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Notification markup sanitization helpers.

/// Strips basic HTML/Pango notification markup (`b`, `i`, `u`, `a`, `span`, `img`),
/// converts `<br>` variants to `\n`, decodes basic XML entities, and normalizes line
/// endings without panicking on malformed or unclosed `<` sequences.
pub fn strip_notification_markup(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut stripped = String::with_capacity(normalized.len());
    let mut rest = normalized.as_str();

    while let Some(lt_idx) = rest.find('<') {
        if let Some(prefix) = rest.get(..lt_idx) {
            stripped.push_str(prefix);
        }
        let after_lt = rest.get(lt_idx..).unwrap_or("");
        if let Some(gt_rel) = after_lt.find('>') {
            let inner = after_lt.get(1..gt_rel).unwrap_or("");
            let (known, is_br) = is_known_markup_tag(inner);
            if known {
                if is_br {
                    stripped.push('\n');
                }
                rest = after_lt.get(gt_rel + 1..).unwrap_or("");
                continue;
            }
            stripped.push('<');
            rest = after_lt.get(1..).unwrap_or("");
        } else {
            stripped.push_str(after_lt);
            rest = "";
            break;
        }
    }
    stripped.push_str(rest);

    decode_basic_entities(&stripped)
}

fn is_known_markup_tag(tag_inner: &str) -> (bool, bool) {
    let trimmed = tag_inner.trim();
    let without_slash = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
    let name_end = without_slash
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(without_slash.len());
    let name = without_slash
        .get(..name_end)
        .unwrap_or("")
        .to_ascii_lowercase();
    if name == "br" {
        (true, true)
    } else {
        let known = matches!(name.as_str(), "b" | "i" | "u" | "a" | "span" | "img");
        (known, false)
    }
}

fn decode_basic_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(amp_idx) = rest.find('&') {
        if let Some(prefix) = rest.get(..amp_idx) {
            out.push_str(prefix);
        }
        let tail = rest.get(amp_idx..).unwrap_or("");
        if let Some(after) = tail.strip_prefix("&amp;") {
            out.push('&');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&lt;") {
            out.push('<');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&gt;") {
            out.push('>');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&quot;") {
            out.push('"');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&apos;") {
            out.push('\'');
            rest = after;
        } else {
            out.push('&');
            rest = tail.get(1..).unwrap_or("");
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_notification_markup_handles_tags_entities_and_unclosed_angles() {
        let raw = "<b>Hello</b> &amp; <i>world</i><br><BR />Line 2<a href=\"https://x\">link</a> &lt;3\r\n2 < 3 and <unclosed";
        let clean = strip_notification_markup(raw);
        assert_eq!(clean, "Hello & world\n\nLine 2link <3\n2 < 3 and <unclosed");
    }

    #[test]
    fn strip_notification_markup_handles_span_img_entities_and_edge_cases() {
        let raw = "<span color=\"#fff\">Test</span> <img src=\"x.png\"/> &quot;ok&quot; &apos;yes&apos; &gt; all &amp;lt;";
        assert_eq!(
            strip_notification_markup(raw),
            "Test  \"ok\" 'yes' > all &lt;"
        );
        assert_eq!(strip_notification_markup("unclosed <b tag"), "unclosed <b tag");
        assert_eq!(strip_notification_markup("a < 3 and b > 1"), "a < 3 and b > 1");
        assert_eq!(strip_notification_markup("trail <"), "trail <");
    }
}
