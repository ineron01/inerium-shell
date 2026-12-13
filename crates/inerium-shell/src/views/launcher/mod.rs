#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod clipboard;
pub mod desktop;
pub mod search;
pub mod windows;

/// Active mode of the native launcher popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherMode {
    Drun,
    Window,
    Clipboard,
    ClipboardImages,
}

impl LauncherMode {
    /// Parses a CLI/IPC mode string into a [`LauncherMode`].
    pub fn parse_mode(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "drun" | "launcher:drun" => Some(Self::Drun),
            "window" | "launcher:window" => Some(Self::Window),
            "clipboard" | "launcher:clipboard" => Some(Self::Clipboard),
            "clipboard-images" | "launcher:clipboard-images" => Some(Self::ClipboardImages),
            _ => None,
        }
    }

    /// Returns the IPC view name associated with this launcher mode.
    pub const fn as_view_name(self) -> &'static str {
        match self {
            Self::Drun => "launcher:drun",
            Self::Window => "launcher:window",
            Self::Clipboard => "launcher:clipboard",
            Self::ClipboardImages => "launcher:clipboard-images",
        }
    }
}

/// Parsed launcher search query with optional `novpn` prefix state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQuery {
    pub raw: String,
    pub term: String,
    pub novpn_prefix: bool,
}

fn strip_prefix_case_insensitive<'a>(s: &'a str, prefix_lower: &str) -> Option<&'a str> {
    let mut s_chars = s.char_indices();
    for expected in prefix_lower.chars() {
        let (_, actual) = s_chars.next()?;
        if !actual.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    match s_chars.next() {
        Some((idx, _)) => s.get(idx..),
        None => Some(""),
    }
}

/// Parses a launcher input string, detecting the `"novpn "` (or `"тщмзт "`) prefix
/// when `novpn_available` is true.
pub fn parse_launcher_query(input: &str, novpn_available: bool) -> ParsedQuery {
    if novpn_available {
        let trimmed_start = input.trim_start();
        if let Some(rest) = strip_prefix_case_insensitive(trimmed_start, "novpn ")
            .or_else(|| strip_prefix_case_insensitive(trimmed_start, "тщмзт "))
        {
            return ParsedQuery {
                raw: input.to_string(),
                term: rest.trim().to_string(),
                novpn_prefix: true,
            };
        }
    }

    ParsedQuery {
        raw: input.to_string(),
        term: input.trim().to_string(),
        novpn_prefix: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_launcher_mode_roundtrip() {
        assert_eq!(LauncherMode::parse_mode("drun"), Some(LauncherMode::Drun));
        assert_eq!(
            LauncherMode::parse_mode("launcher:window"),
            Some(LauncherMode::Window)
        );
        assert_eq!(
            LauncherMode::parse_mode("clipboard"),
            Some(LauncherMode::Clipboard)
        );
        assert_eq!(
            LauncherMode::parse_mode("clipboard-images"),
            Some(LauncherMode::ClipboardImages)
        );
        assert_eq!(LauncherMode::parse_mode("unknown"), None);
        assert_eq!(LauncherMode::Drun.as_view_name(), "launcher:drun");
        assert_eq!(LauncherMode::Window.as_view_name(), "launcher:window");
        assert_eq!(LauncherMode::Clipboard.as_view_name(), "launcher:clipboard");
        assert_eq!(
            LauncherMode::ClipboardImages.as_view_name(),
            "launcher:clipboard-images"
        );
    }

    #[test]
    fn test_parse_launcher_query_novpn_variants() {
        let q1 = parse_launcher_query("novpn telegram", true);
        assert!(q1.novpn_prefix);
        assert_eq!(q1.term, "telegram");

        let q2 = parse_launcher_query("  NOVPN   chrome  ", true);
        assert!(q2.novpn_prefix);
        assert_eq!(q2.term, "chrome");

        let q3 = parse_launcher_query("тщмзт еудупкфь", true);
        assert!(q3.novpn_prefix);
        assert_eq!(q3.term, "еудупкфь");

        let q4 = parse_launcher_query("ТЩМЗТ ", true);
        assert!(q4.novpn_prefix);
        assert_eq!(q4.term, "");

        // Without trailing space, "novpn" is a normal search term.
        let q5 = parse_launcher_query("novpn", true);
        assert!(!q5.novpn_prefix);
        assert_eq!(q5.term, "novpn");

        let q6 = parse_launcher_query("тщмзт", true);
        assert!(!q6.novpn_prefix);
        assert_eq!(q6.term, "тщмзт");

        // Disabled novpn never activates the prefix.
        let q7 = parse_launcher_query("novpn telegram", false);
        assert!(!q7.novpn_prefix);
        assert_eq!(q7.term, "novpn telegram");
    }
}
