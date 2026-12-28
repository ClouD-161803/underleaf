use super::lexer::{read_command_name, skip_ws};
use unicode_normalization::UnicodeNormalization as _;

pub fn accent(name: &str) -> Option<char> {
    Some(match name {
        "'" => '\u{301}',
        "`" => '\u{300}',
        "^" => '\u{302}',
        "\"" => '\u{308}',
        "~" => '\u{303}',
        "=" => '\u{304}',
        "." => '\u{307}',
        "c" => '\u{327}',
        "v" => '\u{30c}',
        "u" => '\u{306}',
        "H" => '\u{30b}',
        "k" => '\u{328}',
        "r" => '\u{30a}',
        "b" => '\u{331}',
        "d" => '\u{323}',
        "t" => '\u{361}',
        _ => return None,
    })
}

pub fn letter(name: &str) -> Option<&'static str> {
    Some(match name {
        "ss" => "ß",
        "SS" => "ẞ",
        "o" => "ø",
        "O" => "Ø",
        "l" => "ł",
        "L" => "Ł",
        "ae" => "æ",
        "AE" => "Æ",
        "oe" => "œ",
        "OE" => "Œ",
        "aa" => "å",
        "AA" => "Å",
        "i" => "i",
        "j" => "j",
        "dh" => "ð",
        "DH" => "Ð",
        "th" => "þ",
        "TH" => "Þ",
        "dj" => "đ",
        "DJ" => "Đ",
        "ng" => "ŋ",
        "NG" => "Ŋ",
        _ => return None,
    })
}

pub fn decode(word: &str) -> String {
    if word.is_ascii() && !word.contains(['\\', '{', '}']) {
        return word.to_string();
    }
    let (mut letters, mut mark, mut at) = (String::new(), None, 0);
    while let Some(ch) = word[at..].chars().next() {
        let mut end = at + ch.len_utf8();
        let mut next = &word[at..end];
        if ch == '\\' {
            let (name, after) = read_command_name(word.as_bytes(), at);
            end = if name.starts_with(char::is_alphabetic) { skip_ws(word.as_bytes(), after) } else { after };
            mark = accent(name).or(mark);
            next = letter(name).unwrap_or("");
        }
        if !next.is_empty() && !matches!(ch, '{' | '}') {
            letters.push_str(next);
            letters.extend(mark.take());
        }
        at = end;
    }
    letters.nfc().collect()
}
