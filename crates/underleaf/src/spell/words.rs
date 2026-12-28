use crate::tex::{decode, prose};
use std::ops::Range;

pub struct Word {
    pub text: String,
    pub place: Range<usize>,
}

pub fn words(text: &str) -> impl Iterator<Item = Word> {
    let places = prose(text).into_iter().filter(|place| {
        !is_rest(&text[..place.start]) && !is_hidden_file(&text[..place.start]) && !is_end_of_link(text, place.start)
    });
    let words = places.map(|place| Word { text: decode(&text[place.clone()]), place });
    words.filter(|word| word.text.chars().nth(1).is_some())
}

/// The name of a file such as `.github`.
fn is_hidden_file(before: &str) -> bool {
    before.strip_suffix('.').is_some_and(|before| before.ends_with([' ', '\n', '{', '/']))
}

/// A link with the end of its address as text, e.g. `\href{https://github.com/a/b}{a/b}`.
fn is_end_of_link(text: &str, at: usize) -> bool {
    let start = text[..at].rfind(|c: char| c == '{' || c.is_whitespace()).unwrap_or(0);
    let Some(address) = text[..start].strip_suffix('}').filter(|_| text[start..].starts_with('{')) else { return false };
    text[start + 1..].split('}').next().is_some_and(|link| address.ends_with(link))
}

/// The rest of a word that starts with a letter in a group, e.g. `\textbf{R}einforcement` and `\lettrine{T}{hroughout}`.
fn is_rest(before: &str) -> bool {
    let group = before.strip_suffix("}{").or(before.strip_suffix('}'));
    let mut letters = group.unwrap_or_default().chars().rev();
    letters.next().is_some_and(char::is_alphabetic) && letters.next() == Some('{')
}
