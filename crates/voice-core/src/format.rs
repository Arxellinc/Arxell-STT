//! Pure, zero-dependency spoken punctuation and English number normalization (ITN).
//!
//! Designed for both finalized transcripts and monotonic streaming dictation:
//! `streaming_safe_prefix` holds back trailing words that could still complete
//! a multi-word spoken command or number sequence so partial words are never
//! prematurely typed into external applications.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attach {
    Left,
    Right,
    Both,
    Standalone,
}

struct PunctRule {
    phrase: &'static [&'static str],
    symbol: &'static str,
    attach: Attach,
    cap_next: bool,
    guarded_single: bool,
}

const PUNCT_RULES: &[PunctRule] = &[
    // 3-word phrases first (longest-match)
    PunctRule {
        phrase: &["dot", "dot", "dot"],
        symbol: "...",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    // 2-word unambiguous phrases
    PunctRule {
        phrase: &["new", "paragraph"],
        symbol: "\n\n",
        attach: Attach::Both,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["new", "line"],
        symbol: "\n",
        attach: Attach::Both,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["line", "break"],
        symbol: "\n",
        attach: Attach::Both,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["exclamation", "point"],
        symbol: "!",
        attach: Attach::Left,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["exclamation", "mark"],
        symbol: "!",
        attach: Attach::Left,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["question", "mark"],
        symbol: "?",
        attach: Attach::Left,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["full", "stop"],
        symbol: ".",
        attach: Attach::Left,
        cap_next: true,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["open", "quote"],
        symbol: "\"",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["open", "quotes"],
        symbol: "\"",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["begin", "quote"],
        symbol: "\"",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["close", "quote"],
        symbol: "\"",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["close", "quotes"],
        symbol: "\"",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["end", "quote"],
        symbol: "\"",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["open", "parenthesis"],
        symbol: "(",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["open", "paren"],
        symbol: "(",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["left", "parenthesis"],
        symbol: "(",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["left", "paren"],
        symbol: "(",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["close", "parenthesis"],
        symbol: ")",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["close", "paren"],
        symbol: ")",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["right", "parenthesis"],
        symbol: ")",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["right", "paren"],
        symbol: ")",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["open", "bracket"],
        symbol: "[",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["left", "bracket"],
        symbol: "[",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["close", "bracket"],
        symbol: "]",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["right", "bracket"],
        symbol: "]",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["at", "sign"],
        symbol: "@",
        attach: Attach::Both,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["hash", "sign"],
        symbol: "#",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["pound", "sign"],
        symbol: "#",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["dollar", "sign"],
        symbol: "$",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["percent", "sign"],
        symbol: "%",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["forward", "slash"],
        symbol: "/",
        attach: Attach::Both,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["back", "slash"],
        symbol: "\\",
        attach: Attach::Both,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["semi", "colon"],
        symbol: ";",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    // Unambiguous single-word punctuation
    PunctRule {
        phrase: &["semicolon"],
        symbol: ";",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["ellipsis"],
        symbol: "...",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["backslash"],
        symbol: "\\",
        attach: Attach::Both,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["underscore"],
        symbol: "_",
        attach: Attach::Both,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["ampersand"],
        symbol: "&",
        attach: Attach::Standalone,
        cap_next: false,
        guarded_single: false,
    },
    PunctRule {
        phrase: &["hashtag"],
        symbol: "#",
        attach: Attach::Right,
        cap_next: false,
        guarded_single: false,
    },
    // Context-guarded single-word punctuation
    PunctRule {
        phrase: &["period"],
        symbol: ".",
        attach: Attach::Left,
        cap_next: true,
        guarded_single: true,
    },
    PunctRule {
        phrase: &["comma"],
        symbol: ",",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: true,
    },
    PunctRule {
        phrase: &["colon"],
        symbol: ":",
        attach: Attach::Left,
        cap_next: false,
        guarded_single: true,
    },
];

/// Words immediately preceding "period"/"comma"/"colon" that indicate prose
/// usage rather than a spoken punctuation command.
const PROSE_BEFORE_PUNCT: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "my", "your", "his", "her", "its", "our",
    "their", "one", "some", "each", "every", "grace", "time", "waiting", "trial", "billing", "pay",
    "long", "short", "brief", "oxford", "serial", "inverted", "semi",
];

/// Words immediately following "period"/"comma"/"colon" that indicate prose.
const PROSE_AFTER_PUNCT: &[&str] = &["of", "for", "in", "is", "was", "were", "are", "has", "have"];

struct Token<'a> {
    raw: &'a str,
    lead_punct: &'a str,
    core_lower: String,
    trail_punct: &'a str,
}

fn tokenize(input: &str) -> Vec<Token<'_>> {
    input
        .split_whitespace()
        .map(|raw| {
            let start = raw
                .find(|c: char| !c.is_ascii_punctuation())
                .unwrap_or(raw.len());
            let end = raw
                .rfind(|c: char| !c.is_ascii_punctuation())
                .map_or(start, |i| {
                    i + raw[i..].chars().next().map_or(0, char::len_utf8)
                });
            let lead_punct = &raw[..start];
            let core = &raw[start..end];
            let trail_punct = &raw[end..];
            Token {
                raw,
                lead_punct,
                core_lower: core.to_ascii_lowercase(),
                trail_punct,
            }
        })
        .collect()
}

fn single_digit(word: &str) -> Option<u64> {
    match word {
        "zero" => Some(0),
        "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        _ => None,
    }
}

fn digit_in_run(word: &str) -> Option<u64> {
    if word == "oh" {
        Some(0)
    } else {
        single_digit(word)
    }
}

fn teen(word: &str) -> Option<u64> {
    match word {
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        "thirteen" => Some(13),
        "fourteen" => Some(14),
        "fifteen" => Some(15),
        "sixteen" => Some(16),
        "seventeen" => Some(17),
        "eighteen" => Some(18),
        "nineteen" => Some(19),
        _ => None,
    }
}

fn tens(word: &str) -> Option<u64> {
    match word {
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" => Some(40),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "seventy" => Some(70),
        "eighty" => Some(80),
        "ninety" => Some(90),
        _ => None,
    }
}

fn scale(word: &str) -> Option<u64> {
    match word {
        "thousand" => Some(1_000),
        "million" => Some(1_000_000),
        "billion" => Some(1_000_000_000),
        _ => None,
    }
}

fn is_number_word(word: &str) -> bool {
    single_digit(word).is_some()
        || teen(word).is_some()
        || tens(word).is_some()
        || scale(word).is_some()
        || word == "hundred"
}

fn is_token_clean(tok: &Token<'_>) -> bool {
    tok.lead_punct.is_empty() && tok.trail_punct.is_empty()
}

/// Parse a cardinal number phrase starting at `tokens[start]`.
/// Returns `(value, consumed_count, is_single_small_digit)`.
fn parse_cardinal(tokens: &[Token<'_>], start: usize) -> Option<(u64, usize, bool)> {
    let mut i = start;
    let mut total: u64 = 0;
    let mut current: u64 = 0;
    let mut consumed = 0usize;
    let mut saw_any = false;
    let mut saw_multiplier_or_large = false;

    while i < tokens.len() {
        let w = tokens[i].core_lower.as_str();
        // Do not cross sentence-ending punctuation inside a number phrase.
        if consumed > 0 && !tokens[i].lead_punct.is_empty() {
            break;
        }
        if let Some(d) = single_digit(w) {
            // Two consecutive single digits (e.g. "one two") are a digit run, not a cardinal.
            if current > 0 && !current.is_multiple_of(10) && !current.is_multiple_of(100) {
                break;
            }
            if saw_any && current == 0 && total == 0 {
                break;
            }
            current = current.checked_add(d)?;
            saw_any = true;
            consumed += 1;
            if !tokens[i].trail_punct.is_empty() {
                break;
            }
            i += 1;
        } else if let Some(t) = teen(w) {
            if !current.is_multiple_of(100) {
                break;
            }
            current = current.checked_add(t)?;
            saw_any = true;
            saw_multiplier_or_large = true;
            consumed += 1;
            if !tokens[i].trail_punct.is_empty() {
                break;
            }
            i += 1;
        } else if let Some(t) = tens(w) {
            if !current.is_multiple_of(100) {
                break;
            }
            current = current.checked_add(t)?;
            saw_any = true;
            saw_multiplier_or_large = true;
            consumed += 1;
            if !tokens[i].trail_punct.is_empty() {
                break;
            }
            i += 1;
        } else if w == "hundred" && saw_any && current > 0 && current < 100 {
            current = current.checked_mul(100)?;
            saw_multiplier_or_large = true;
            consumed += 1;
            if !tokens[i].trail_punct.is_empty() {
                break;
            }
            i += 1;
            // Allow optional "and" after "hundred" if followed by a number word.
            if i + 1 < tokens.len()
                && tokens[i].core_lower == "and"
                && is_token_clean(&tokens[i])
                && (single_digit(&tokens[i + 1].core_lower).is_some()
                    || teen(&tokens[i + 1].core_lower).is_some()
                    || tens(&tokens[i + 1].core_lower).is_some())
            {
                consumed += 1;
                i += 1;
            }
        } else if let Some(mult) = scale(w) {
            if !saw_any || current == 0 {
                break;
            }
            total = total.checked_add(current.checked_mul(mult)?)?;
            current = 0;
            saw_multiplier_or_large = true;
            consumed += 1;
            if !tokens[i].trail_punct.is_empty() {
                break;
            }
            i += 1;
        } else {
            break;
        }
    }

    if !saw_any {
        return None;
    }
    let val = total.checked_add(current)?;
    let single_small = consumed == 1 && !saw_multiplier_or_large && val < 10;
    Some((val, consumed, single_small))
}

/// Try to parse a digit sequence (2+ consecutive single-digit words like "one two three").
/// Also supports "oh" as 0 inside a digit sequence once a real digit is present.
fn parse_digit_run(tokens: &[Token<'_>], start: usize) -> Option<(String, usize)> {
    // Must start with a real digit word (not lone "oh" unless followed by a real digit).
    let first = &tokens[start];
    if !first.lead_punct.is_empty() {
        return None;
    }
    let first_is_digit = single_digit(&first.core_lower).is_some();
    if !first_is_digit {
        return None;
    }
    let mut digits = String::new();
    let mut i = start;
    while i < tokens.len() {
        if i > start && !tokens[i].lead_punct.is_empty() {
            break;
        }
        let Some(d) = digit_in_run(&tokens[i].core_lower) else {
            break;
        };
        // If followed by "hundred"/"thousand"/"million"/"billion", this is a cardinal, not a digit run.
        if i + 1 < tokens.len()
            && tokens[i].trail_punct.is_empty()
            && (tokens[i + 1].core_lower == "hundred" || scale(&tokens[i + 1].core_lower).is_some())
        {
            break;
        }
        digits.push(char::from(b'0' + d as u8));
        i += 1;
        if !tokens[i - 1].trail_punct.is_empty() {
            // Allow comma-separated digit runs like "one, two, three" ONLY if
            // the trailing punctuation is a comma and the next token is also a digit.
            let trail = tokens[i - 1].trail_punct;
            if trail == "," && i < tokens.len() && digit_in_run(&tokens[i].core_lower).is_some() {
                continue;
            }
            break;
        }
    }
    if digits.len() >= 2 {
        Some((digits, i - start))
    } else {
        None
    }
}

fn try_parse_number(tokens: &[Token<'_>], start: usize) -> Option<(String, usize, &'static str)> {
    // 1. Check for a digit run first (e.g. "one two three four" -> "1234").
    if let Some((digits, count)) = parse_digit_run(tokens, start) {
        let last_trail = tokens[start + count - 1].trail_punct;
        let _ = last_trail;
        return Some((digits, count, ""));
    }

    // 2. Check for cardinal (+ optional decimal / percent / dollars).
    let (val, mut count, single_small) = parse_cardinal(tokens, start)?;
    let mut formatted = val.to_string();
    let mut has_decimal = false;
    let mut has_unit = false;

    // Optional decimal: "<num> point <digit>+"
    let after_card = start + count;
    if tokens[after_card - 1].trail_punct.is_empty()
        && after_card + 1 < tokens.len()
        && tokens[after_card].core_lower == "point"
        && is_token_clean(&tokens[after_card])
        && digit_in_run(&tokens[after_card + 1].core_lower).is_some()
    {
        formatted.push('.');
        let mut j = after_card + 1;
        while j < tokens.len() {
            if j > after_card + 1 && !tokens[j].lead_punct.is_empty() {
                break;
            }
            let Some(d) = digit_in_run(&tokens[j].core_lower) else {
                break;
            };
            formatted.push(char::from(b'0' + d as u8));
            j += 1;
            if !tokens[j - 1].trail_punct.is_empty() {
                break;
            }
        }
        count = j - start;
        has_decimal = true;
    }

    // Optional unit: "percent" or "dollars"/"dollar"
    let after_num = start + count;
    let mut prefix = "";
    if tokens[after_num - 1].trail_punct.is_empty() && after_num < tokens.len() {
        let next = tokens[after_num].core_lower.as_str();
        if next == "percent" && tokens[after_num].lead_punct.is_empty() {
            formatted.push('%');
            count += 1;
            has_unit = true;
        } else if (next == "dollars" || next == "dollar") && tokens[after_num].lead_punct.is_empty()
        {
            prefix = "$";
            count += 1;
            has_unit = true;
        }
    }

    // Leave standalone single-digit words ("one", "two", ..., "nine") in ordinary prose.
    if single_small && !has_decimal && !has_unit {
        return None;
    }

    Some((formatted, count, prefix))
}

fn match_punct_rule(tokens: &[Token<'_>], i: usize) -> Option<&'static PunctRule> {
    for rule in PUNCT_RULES {
        let len = rule.phrase.len();
        if i + len > tokens.len() {
            continue;
        }
        if !rule
            .phrase
            .iter()
            .enumerate()
            .all(|(k, &w)| tokens[i + k].core_lower == w)
        {
            continue;
        }
        if rule.guarded_single {
            if i == 0 {
                continue;
            }
            let prev = tokens[i - 1].core_lower.as_str();
            if PROSE_BEFORE_PUNCT.contains(&prev) {
                continue;
            }
            if i + 1 < tokens.len() {
                let next = tokens[i + 1].core_lower.as_str();
                if PROSE_AFTER_PUNCT.contains(&next) {
                    continue;
                }
            }
        }
        return Some(rule);
    }
    None
}

fn capitalize_first_alpha(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for c in s.chars() {
        if !done && c.is_alphabetic() {
            for up in c.to_uppercase() {
                out.push(up);
            }
            done = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// Apply spoken punctuation and English number normalization to `input`.
pub fn format_text(input: &str) -> String {
    let tokens = tokenize(input);
    if tokens.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(input.len());
    let mut attach_next_left = false;
    let mut cap_next = false;
    let mut i = 0usize;

    while i < tokens.len() {
        if let Some(rule) = match_punct_rule(&tokens, i) {
            match rule.attach {
                Attach::Left => {
                    // Replace weak model-predicted trailing punctuation (e.g. "," or ".")
                    // before an explicitly spoken mark like "exclamation point".
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    if matches!(rule.symbol, "!" | "?" | "." | "," | ";" | ":" | "...") {
                        while out.ends_with(',') || out.ends_with('.') || out.ends_with(';') {
                            out.pop();
                        }
                    }
                    out.push_str(rule.symbol);
                    attach_next_left = false;
                }
                Attach::Right => {
                    if !out.is_empty() && !attach_next_left && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push_str(rule.symbol);
                    attach_next_left = true;
                }
                Attach::Both => {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    out.push_str(rule.symbol);
                    attach_next_left = true;
                }
                Attach::Standalone => {
                    if !out.is_empty() && !attach_next_left && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push_str(rule.symbol);
                    attach_next_left = false;
                }
            }
            if rule.cap_next {
                cap_next = true;
            }
            i += rule.phrase.len();
            continue;
        }

        if let Some((num, count, prefix)) = try_parse_number(&tokens, i) {
            if !out.is_empty() && !attach_next_left && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(tokens[i].lead_punct);
            out.push_str(prefix);
            out.push_str(&num);
            out.push_str(tokens[i + count - 1].trail_punct);
            attach_next_left = false;
            cap_next = false;
            i += count;
            continue;
        }

        if !out.is_empty() && !attach_next_left && !out.ends_with(' ') {
            out.push(' ');
        }
        let word = tokens[i].raw;
        if cap_next {
            out.push_str(&capitalize_first_alpha(word));
            cap_next = false;
        } else {
            out.push_str(word);
        }
        attach_next_left = false;
        i += 1;
    }

    out
}

const QUESTION_STARTERS: &[&str] = &[
    "what", "who", "where", "when", "why", "how", "is", "are", "was", "were", "do", "does", "did",
    "can", "could", "would", "will", "should", "have", "has",
];

/// Capitalize the leading word of an utterance unless it looks like a path or
/// code identifier. Shared by streaming and finalized formatting so leading
/// capitalization never causes a mid-stream prefix revision.
pub fn capitalize_sentence_start(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let first_word = trimmed.split_whitespace().next().unwrap_or("");
    let looks_like_code =
        first_word.contains('/') || first_word.contains('\\') || first_word.contains('_');
    if looks_like_code {
        trimmed.to_owned()
    } else {
        capitalize_first_alpha(trimmed)
    }
}

/// Ensure a finalized utterance has leading capitalization and terminal
/// punctuation (`.` or `?` for clear questions) when the recognizer omitted it.
/// Leaves single-word fragments, paths/identifiers, and already-punctuated text intact.
pub fn finalize_punctuation(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let first_word = trimmed.split_whitespace().next().unwrap_or("");
    let looks_like_code =
        first_word.contains('/') || first_word.contains('\\') || first_word.contains('_');
    let mut out = capitalize_sentence_start(trimmed);
    let word_count = out.split_whitespace().count();
    let ends_punct = out.ends_with(|c: char| {
        matches!(
            c,
            '.' | '!' | '?' | ':' | ';' | ',' | '"' | '\'' | ')' | ']' | '\n'
        )
    });
    if word_count >= 2 && !ends_punct && !looks_like_code {
        // Inspect the last sentence segment (after any prior `. ! ? \n`).
        let tail = out
            .rsplit(['.', '!', '?', '\n'])
            .next()
            .unwrap_or(&out)
            .trim();
        let mut words = tail.split_whitespace().map(|w| {
            w.trim_matches(|c: char| c.is_ascii_punctuation())
                .to_ascii_lowercase()
        });
        let first = words.next().unwrap_or_default();
        let second = words.next().unwrap_or_default();
        let is_question = QUESTION_STARTERS.contains(&first.as_str())
            && !matches!(
                (first.as_str(), second.as_str()),
                ("how", "to") | ("what", "a") | ("what", "an")
            );
        out.push(if is_question { '?' } else { '.' });
    }
    out
}

/// Return the leading byte slice of `raw` safe to stream-deliver without
/// prematurely typing words that could still complete a multi-word spoken
/// punctuation phrase or number run.
pub fn streaming_safe_prefix(raw: &str) -> &str {
    let trimmed = raw.trim_end();
    if trimmed.is_empty() {
        return "";
    }
    // Collect (byte_start, lowercase_core) for each whitespace-delimited word.
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut pos = 0usize;
    for part in trimmed.split_whitespace() {
        let offset = trimmed[pos..].find(part).unwrap_or(0) + pos;
        pos = offset + part.len();
        let core = part
            .trim_matches(|c: char| c.is_ascii_punctuation())
            .to_ascii_lowercase();
        words.push((offset, core));
    }
    if words.is_empty() {
        return "";
    }

    let mut cut_index = words.len();

    // 1. Hold back trailing number words (could be part of a digit run, compound
    //    cardinal, decimal, currency, or percentage).
    let mut num_start = words.len();
    while num_start > 0 {
        let w = words[num_start - 1].1.as_str();
        if is_number_word(w) || w == "point" || w == "oh" || w == "and" {
            num_start -= 1;
        } else {
            break;
        }
    }
    // Don't hold back a lone trailing "and" or "oh" unless preceded by a number word.
    while num_start < words.len() && matches!(words[num_start].1.as_str(), "and" | "oh" | "point") {
        num_start += 1;
    }
    if num_start < cut_index {
        cut_index = num_start;
    }

    // 2. Hold back any trailing 1- or 2-word prefix of a multi-word punctuation rule.
    let max_prefix = 2usize.min(cut_index);
    for len in (1..=max_prefix).rev() {
        let tail = &words[cut_index - len..cut_index];
        let is_prefix = PUNCT_RULES.iter().any(|rule| {
            rule.phrase.len() > len
                && rule
                    .phrase
                    .iter()
                    .take(len)
                    .zip(tail.iter())
                    .all(|(&expected, (_, actual))| expected == actual)
        });
        if is_prefix {
            cut_index -= len;
            break;
        }
    }

    // 3. Hold back a trailing context-guarded single-word punctuation rule
    //    ("period", "comma", "colon") until the next word clarifies whether
    //    it is prose (e.g. "period of time") or spoken punctuation.
    if cut_index > 0 {
        let last = words[cut_index - 1].1.as_str();
        let is_guarded_single = PUNCT_RULES
            .iter()
            .any(|rule| rule.guarded_single && rule.phrase == [last]);
        if is_guarded_single {
            cut_index -= 1;
        }
    }

    if cut_index == 0 {
        ""
    } else if cut_index == words.len() {
        trimmed
    } else {
        trimmed[..words[cut_index].0].trim_end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_punctuation_replaces_phrases_and_deduplicates_model_marks() {
        assert_eq!(format_text("Hello world exclamation point"), "Hello world!");
        assert_eq!(
            format_text("Hello world, exclamation point."),
            "Hello world!"
        );
        assert_eq!(
            format_text("Are you ready question mark yes exclamation mark"),
            "Are you ready? Yes!"
        );
        assert_eq!(
            format_text("He said open quote hello close quote period"),
            "He said \"hello\"."
        );
        assert_eq!(
            format_text("Item open paren one close paren semicolon next"),
            "Item (one); next"
        );
        assert_eq!(
            format_text("user at sign example dot dot dot"),
            "user@example..."
        );
        assert_eq!(
            format_text("src forward slash main underscore test"),
            "src/main_test"
        );
        assert_eq!(
            format_text("First line new line second line new paragraph third"),
            "First line\nSecond line\n\nThird"
        );
    }

    #[test]
    fn single_word_punctuation_guards_ordinary_prose() {
        assert_eq!(
            format_text("It was a long period of time"),
            "It was a long period of time"
        );
        assert_eq!(
            format_text("Use an oxford comma here"),
            "Use an oxford comma here"
        );
        assert_eq!(format_text("Period is a word"), "Period is a word");
        assert_eq!(
            format_text("First item comma second item period"),
            "First item, second item."
        );
        assert_eq!(format_text("Note colon check logs"), "Note: check logs");
    }

    #[test]
    fn english_number_itn_handles_runs_cardinals_decimals_and_units() {
        assert_eq!(format_text("Call one two three four"), "Call 1234");
        assert_eq!(format_text("Code four oh five nine"), "Code 4059");
        assert_eq!(format_text("one, two, three"), "123");
        assert_eq!(format_text("I have twenty five apples"), "I have 25 apples");
        assert_eq!(
            format_text("Total is two hundred and fifty"),
            "Total is 250"
        );
        assert_eq!(
            format_text("About one thousand two hundred thirty four"),
            "About 1234"
        );
        assert_eq!(format_text("Pi is three point one four"), "Pi is 3.14");
        assert_eq!(format_text("Costs five dollars"), "Costs $5");
        assert_eq!(format_text("Up fifty percent today"), "Up 50% today");
        assert_eq!(format_text("Ten items"), "10 items");
    }

    #[test]
    fn lone_small_numbers_stay_words_in_prose() {
        assert_eq!(
            format_text("One of my friends has two cats"),
            "One of my friends has two cats"
        );
        assert_eq!(format_text("Oh really"), "Oh really");
    }

    #[test]
    fn finalize_punctuation_rescues_missing_periods_and_questions() {
        assert_eq!(
            finalize_punctuation("please check the build"),
            "Please check the build."
        );
        assert_eq!(
            finalize_punctuation("can you check the build"),
            "Can you check the build?"
        );
        assert_eq!(
            finalize_punctuation("how does this work"),
            "How does this work?"
        );
        assert_eq!(
            finalize_punctuation("how to configure this"),
            "How to configure this."
        );
        assert_eq!(finalize_punctuation("Already done!"), "Already done!");
        assert_eq!(finalize_punctuation("hello"), "Hello");
        assert_eq!(finalize_punctuation("src/main_test"), "src/main_test");
    }

    #[test]
    fn streaming_safe_prefix_holds_back_partial_commands_and_number_runs() {
        assert_eq!(streaming_safe_prefix("Hello exclamation"), "Hello");
        assert_eq!(streaming_safe_prefix("Are you question"), "Are you");
        assert_eq!(streaming_safe_prefix("Say open"), "Say");
        assert_eq!(streaming_safe_prefix("Call one two"), "Call");
        assert_eq!(streaming_safe_prefix("Costs twenty"), "Costs");
        assert_eq!(streaming_safe_prefix("Hello world"), "Hello world");
        assert_eq!(streaming_safe_prefix("one two"), "");
        assert_eq!(streaming_safe_prefix("Wait period"), "Wait");
        assert_eq!(streaming_safe_prefix("Wait period of"), "Wait period of");
    }

    #[test]
    fn streaming_sentence_start_matches_finalized_prefix() {
        let streamed =
            capitalize_sentence_start(&format_text(streaming_safe_prefix("hello world")));
        let finalized = finalize_punctuation(&format_text("hello world"));
        assert!(finalized.starts_with(&streamed));
        assert_eq!(capitalize_sentence_start("src/main_test"), "src/main_test");
    }
}
