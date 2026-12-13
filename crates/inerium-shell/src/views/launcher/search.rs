#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::HashSet;

/// Ported from `system/usr/bin/inerium-desktop-indexer`.
const KNOWN_ALIASES: &[(&str, &[&str])] = &[
    (
        "telegram",
        &["телеграм", "телеграмм", "телега", "тг", "tg", "tlg", "тлг"],
    ),
    (
        "direct",
        &["директ", "прямой", "безвпн", "вшкусе", "ghtvjq"],
    ),
    ("novpn", &["безвпн", "директ", "прямой", "тщмзт", "без"]),
    ("vpn", &["впн", "мзт", "ызт"]),
    ("chrome", &["хром", "гугл", "гуглхром", "скщьу"]),
    ("google-chrome", &["хром", "гугл", "гуглхром", "скщьу"]),
    ("google", &["гугл"]),
    (
        "firefox",
        &["файрфокс", "фаерфокс", "огнелис", "лиса", "мозилла"],
    ),
    ("brave", &["брейв", "браве"]),
    ("code", &["код", "вскод", "вижуал"]),
    ("vscodium", &["код", "вскод", "кодиум"]),
    ("alacritty", &["алакритти", "терминал", "консоль"]),
    ("kitty", &["китти", "терминал", "консоль"]),
    ("discord", &["дискорд", "дс"]),
    ("vesktop", &["дискорд", "вескотоп"]),
    ("steam", &["стим", "игры"]),
    ("spotify", &["спотифай", "музыка"]),
    ("obs", &["обс", "запись", "стрим"]),
    ("vlc", &["влс", "видеоплеер", "плеер"]),
    ("thunar", &["тунар", "файлы", "проводник"]),
    ("dolphin", &["дельфин", "файлы", "проводник"]),
    ("calculator", &["калькулятор", "calc", "счет"]),
    ("kcalc", &["калькулятор"]),
    ("galculator", &["калькулятор"]),
    ("qalculate", &["калькулятор"]),
    ("bottles", &["бутылки", "вайн"]),
    ("heroic", &["хероик", "игры"]),
    ("waydroid", &["вайдроид", "андроид"]),
    ("amneziavpn", &["амнезия", "впн", "мзт", "ызт"]),
    ("amnezia", &["амнезия", "впн", "мзт", "ызт"]),
    ("mcontrolcenter", &["мсс", "кулеры", "вентиляторы"]),
    ("btop", &["битоп", "монитор", "процессы"]),
    ("obsidian", &["обсидиан", "заметки"]),
    ("antigravity", &["антигравити", "аги"]),
    ("pavucontrol", &["громкость", "микшер", "звук"]),
    ("blueman", &["блютуз", "блютус"]),
    (
        "btrfs-assistant",
        &["бтрфс", "снапшоты", "снимки", "бэкапы"],
    ),
    ("settings", &["настройки", "параметры"]),
    ("systemsettings", &["настройки", "параметры"]),
    ("terminal", &["терминал", "консоль"]),
    ("gimp", &["гимп", "фотошоп"]),
    ("mpv", &["мпв", "видеоплеер", "плеер"]),
    ("clapper", &["клаппер", "видеоплеер", "плеер", "видео"]),
    (
        "oculante",
        &["окуланте", "просмотрщик", "картинки", "фото"],
    ),
];

#[inline]
const fn map_qwerty_char(ch: char) -> char {
    match ch {
        '`' => 'ё',
        'q' => 'й',
        'w' => 'ц',
        'e' => 'у',
        'r' => 'к',
        't' => 'е',
        'y' => 'н',
        'u' => 'г',
        'i' => 'ш',
        'o' => 'щ',
        'p' => 'з',
        '[' => 'х',
        ']' => 'ъ',
        'a' => 'ф',
        's' => 'ы',
        'd' => 'в',
        'f' => 'а',
        'g' => 'п',
        'h' => 'р',
        'j' => 'о',
        'k' => 'л',
        'l' => 'д',
        ';' => 'ж',
        '\'' => 'э',
        'z' => 'я',
        'x' => 'ч',
        'c' => 'с',
        'v' => 'м',
        'b' => 'и',
        'n' => 'т',
        'm' => 'ь',
        ',' => 'б',
        '.' => 'ю',
        '/' => '.',
        '~' => 'Ё',
        'Q' => 'Й',
        'W' => 'Ц',
        'E' => 'У',
        'R' => 'К',
        'T' => 'Е',
        'Y' => 'Н',
        'U' => 'Г',
        'I' => 'Ш',
        'O' => 'Щ',
        'P' => 'З',
        '{' => 'Х',
        '}' => 'Ъ',
        'A' => 'Ф',
        'S' => 'Ы',
        'D' => 'В',
        'F' => 'А',
        'G' => 'П',
        'H' => 'Р',
        'J' => 'О',
        'K' => 'Л',
        'L' => 'Д',
        ':' => 'Ж',
        '"' => 'Э',
        'Z' => 'Я',
        'X' => 'Ч',
        'C' => 'С',
        'V' => 'М',
        'B' => 'И',
        'N' => 'Т',
        'M' => 'Ь',
        '<' => 'Б',
        '>' => 'Ю',
        '?' => ',',
        other => other,
    }
}

#[inline]
const fn map_jcuken_char(ch: char) -> char {
    match ch {
        'ё' => '`',
        'й' => 'q',
        'ц' => 'w',
        'у' => 'e',
        'к' => 'r',
        'е' => 't',
        'н' => 'y',
        'г' => 'u',
        'ш' => 'i',
        'щ' => 'o',
        'з' => 'p',
        'х' => '[',
        'ъ' => ']',
        'ф' => 'a',
        'ы' => 's',
        'в' => 'd',
        'а' => 'f',
        'п' => 'g',
        'р' => 'h',
        'о' => 'j',
        'л' => 'k',
        'д' => 'l',
        'ж' => ';',
        'э' => '\'',
        'я' => 'z',
        'ч' => 'x',
        'с' => 'c',
        'м' => 'v',
        'и' => 'b',
        'т' => 'n',
        'ь' => 'm',
        'б' => ',',
        'ю' => '.',
        '.' => '/',
        'Ё' => '~',
        'Й' => 'Q',
        'Ц' => 'W',
        'У' => 'E',
        'К' => 'R',
        'Е' => 'T',
        'Н' => 'Y',
        'Г' => 'U',
        'Ш' => 'I',
        'Щ' => 'O',
        'З' => 'P',
        'Х' => '{',
        'Ъ' => '}',
        'Ф' => 'A',
        'Ы' => 'S',
        'В' => 'D',
        'А' => 'F',
        'П' => 'G',
        'Р' => 'H',
        'О' => 'J',
        'Л' => 'K',
        'Д' => 'L',
        'Ж' => ':',
        'Э' => '"',
        'Я' => 'Z',
        'Ч' => 'X',
        'С' => 'C',
        'М' => 'V',
        'И' => 'B',
        'Т' => 'N',
        'Ь' => 'M',
        'Б' => '<',
        'Ю' => '>',
        ',' => '?',
        other => other,
    }
}

/// Converts a QWERTY-typed string into its JCUKEN (Russian) layout equivalent.
pub fn qwerty_to_jcuken(s: &str) -> String {
    s.chars().map(map_qwerty_char).collect()
}

/// Converts a JCUKEN-typed string into its QWERTY (English) layout equivalent.
pub fn jcuken_to_qwerty(s: &str) -> String {
    s.chars().map(map_jcuken_char).collect()
}

fn push_unique(out: &mut Vec<String>, seen: &mut HashSet<String>, value: String) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    let normalized = trimmed.to_lowercase();
    if seen.insert(normalized.clone()) {
        out.push(normalized);
    }
}

fn expand_token_aliases(token: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    let candidates = [
        token.to_string(),
        qwerty_to_jcuken(token),
        jcuken_to_qwerty(token),
    ];

    for cand in &candidates {
        let is_prefix_eligible = cand.chars().count() >= 3;
        for &(key, aliases) in KNOWN_ALIASES {
            if cand == key {
                push_unique(&mut results, &mut seen, key.to_string());
                for &alias in aliases {
                    push_unique(&mut results, &mut seen, alias.to_string());
                }
            } else if aliases.contains(&cand.as_str())
                || (is_prefix_eligible && aliases.iter().any(|a| a.starts_with(cand.as_str())))
            {
                push_unique(&mut results, &mut seen, key.to_string());
            }
        }
    }

    results
}

/// Expands a search query into normalized lowercase variants including
/// QWERTY <-> JCUKEN layout inversions and token-level alias expansions.
pub fn expand_query_variants(query: &str) -> Vec<String> {
    let normalized = query.trim().to_lowercase();
    if normalized.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let q_to_j = qwerty_to_jcuken(&normalized);
    let j_to_q = jcuken_to_qwerty(&normalized);

    push_unique(&mut out, &mut seen, normalized.clone());
    push_unique(&mut out, &mut seen, q_to_j.clone());
    push_unique(&mut out, &mut seen, j_to_q.clone());

    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.len() == 1 {
        if let Some(&single) = tokens.first() {
            for expanded in expand_token_aliases(single) {
                push_unique(&mut out, &mut seen, expanded);
            }
        }
    } else if tokens.len() > 1 {
        for (idx, &tok) in tokens.iter().enumerate() {
            for alias in expand_token_aliases(tok) {
                let mut rebuilt = Vec::with_capacity(tokens.len());
                for (j, &orig) in tokens.iter().enumerate() {
                    if j == idx {
                        rebuilt.push(alias.as_str());
                    } else {
                        rebuilt.push(orig);
                    }
                }
                push_unique(&mut out, &mut seen, rebuilt.join(" "));
            }
        }
    }

    out
}

fn is_word_boundary_match(haystack: &str, needle: &str) -> bool {
    if haystack.starts_with(needle) {
        return true;
    }
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && word.starts_with(needle))
}

fn subsequence_score(haystack: &str, needle: &str, base_score: u32) -> Option<u32> {
    let needle_len = needle.chars().count();
    if needle_len < 3 {
        return None;
    }

    let mut needle_chars = needle.chars();
    let mut current = needle_chars.next()?;
    let mut gaps: u32 = 0;
    let mut started = false;

    for ch in haystack.chars() {
        if ch == current {
            started = true;
            if let Some(next_ch) = needle_chars.next() {
                current = next_ch;
            } else {
                let penalty = gaps.min(base_score.saturating_sub(20));
                return Some(base_score.saturating_sub(penalty));
            }
        } else if started {
            gaps = gaps.saturating_add(1);
        }
    }

    None
}

fn score_single_term(term: &str, primary_lower: &str, secondary_lower: &[String]) -> Option<u32> {
    if term.is_empty() {
        return None;
    }

    if primary_lower == term {
        return Some(1000);
    }
    if primary_lower.starts_with(term) {
        return Some(900);
    }
    if is_word_boundary_match(primary_lower, term) {
        return Some(800);
    }
    if primary_lower.contains(term) {
        return Some(700);
    }

    let mut best_secondary: Option<u32> = None;
    for field in secondary_lower {
        if field.is_empty() {
            continue;
        }
        let s = if field == term || field.starts_with(term) {
            Some(550)
        } else if is_word_boundary_match(field, term) {
            Some(500)
        } else if field.contains(term) {
            Some(450)
        } else {
            None
        };
        if let Some(val) = s {
            best_secondary = Some(best_secondary.map_or(val, |prev| prev.max(val)));
        }
    }
    if best_secondary.is_some() {
        return best_secondary;
    }

    if let Some(sub) = subsequence_score(primary_lower, term, 300) {
        return Some(sub);
    }

    let mut best_sub_sec: Option<u32> = None;
    for field in secondary_lower {
        if let Some(sub) = subsequence_score(field, term, 200) {
            best_sub_sec = Some(best_sub_sec.map_or(sub, |prev| prev.max(sub)));
        }
    }
    best_sub_sec
}

fn score_multi_word(
    words: &[&str],
    primary_lower: &str,
    secondary_lower: &[String],
) -> Option<u32> {
    if words.is_empty() {
        return None;
    }

    let mut total: u32 = 0;
    let mut count: u32 = 0;

    for &word in words {
        let mut word_variants = Vec::new();
        let mut seen = HashSet::new();
        push_unique(&mut word_variants, &mut seen, word.to_string());
        push_unique(&mut word_variants, &mut seen, qwerty_to_jcuken(word));
        push_unique(&mut word_variants, &mut seen, jcuken_to_qwerty(word));
        for alias in expand_token_aliases(word) {
            push_unique(&mut word_variants, &mut seen, alias);
        }

        let mut best_word_score: Option<u32> = None;
        for wv in &word_variants {
            if let Some(s) = score_single_term(wv, primary_lower, secondary_lower) {
                best_word_score = Some(best_word_score.map_or(s, |prev| prev.max(s)));
            }
        }

        let matched = best_word_score?;
        total = total.saturating_add(matched);
        count = count.saturating_add(1);
    }

    total.checked_div(count)
}

/// Scores how well `query_variants` match `primary_name` and `secondary_fields`.
/// Returns `Some(0)` for empty queries and `None` when no variant matches.
pub fn score_text_match(
    query_variants: &[String],
    primary_name: &str,
    secondary_fields: &[&str],
) -> Option<u32> {
    if query_variants.iter().all(|v| v.trim().is_empty()) {
        return Some(0);
    }

    let primary_lower = primary_name.to_lowercase();
    let secondary_lower: Vec<String> = secondary_fields
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut best: Option<u32> = None;
    for variant in query_variants {
        let v = variant.trim();
        if v.is_empty() {
            continue;
        }
        let words: Vec<&str> = v.split_whitespace().collect();
        let score = if words.len() > 1 {
            score_single_term(v, &primary_lower, &secondary_lower)
                .or_else(|| score_multi_word(&words, &primary_lower, &secondary_lower))
        } else {
            score_single_term(v, &primary_lower, &secondary_lower)
        };
        if let Some(s) = score {
            best = Some(best.map_or(s, |prev| prev.max(s)));
        }
    }

    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qwerty_jcuken_roundtrip() {
        assert_eq!(qwerty_to_jcuken("telegram"), "еудупкфь");
        assert_eq!(jcuken_to_qwerty("еудупкфь"), "telegram");
        assert_eq!(qwerty_to_jcuken("`~/?"), "ёЁ.,");
        assert_eq!(jcuken_to_qwerty("ёЁ.,"), "`~/?");
    }

    #[test]
    fn test_expand_query_variants_aliases_and_layout() {
        let tg_layout = expand_query_variants("еудупкфь");
        assert!(tg_layout.contains(&"telegram".to_string()));

        let tg_alias = expand_query_variants("тг");
        assert!(tg_alias.contains(&"telegram".to_string()));

        let chrome_alias = expand_query_variants("хром");
        assert!(chrome_alias.contains(&"chrome".to_string()));

        let calc_alias = expand_query_variants("калькулятор");
        assert!(calc_alias.contains(&"calculator".to_string()));
    }

    #[test]
    fn test_score_text_match_ranking() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(score_text_match(&empty, "Telegram", &[]), Some(0));

        let v_tg = expand_query_variants("тг");
        let s_tg = score_text_match(&v_tg, "Telegram Desktop", &["org.telegram.desktop.desktop"]);
        assert!(s_tg.is_some());

        let v_layout = expand_query_variants("еудупкфь");
        let s_layout = score_text_match(&v_layout, "Telegram Desktop", &[]);
        assert!(s_layout.is_some());

        let v_chrome = expand_query_variants("хром");
        let s_chrome = score_text_match(&v_chrome, "Google Chrome", &["google-chrome"]);
        assert!(s_chrome.is_some());

        let v_calc = expand_query_variants("калькулятор");
        let s_calc = score_text_match(&v_calc, "Calculator", &["kcalc"]);
        assert_eq!(s_calc, Some(1000));

        let v_multi = expand_query_variants("google хром");
        let s_multi = score_text_match(&v_multi, "Google Chrome", &[]);
        assert!(s_multi.is_some());
    }

    #[test]
    fn test_prefix_alias_matching_and_anti_noise() {
        let v_chrome = expand_query_variants("хро");
        assert!(score_text_match(&v_chrome, "Google Chrome", &[]).is_some());

        let v_tg = expand_query_variants("теле");
        assert!(score_text_match(&v_tg, "Telegram Desktop", &[]).is_some());

        let v_calc = expand_query_variants("кальк");
        assert!(score_text_match(&v_calc, "Calculator", &[]).is_some());

        // 2-char layout inversion ("тг" -> "nu") must not subsequence-match unrelated apps.
        let v_short = expand_query_variants("тг");
        assert_eq!(score_text_match(&v_short, "Nautilus", &[]), None);
    }
}
