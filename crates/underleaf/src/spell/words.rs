use crate::tex::{decode, prose};
use std::ops::Range;

pub struct Word {
    pub text: String,
    pub place: Range<usize>,
}

pub fn words(text: &str) -> impl Iterator<Item = Word> {
    let places = prose(text).into_iter().filter(|place| !is_rest(&text[..place.start]));
    let words = places.map(|place| Word { text: decode(&text[place.clone()]), place });
    words.filter(|word| word.text.chars().nth(1).is_some())
}

/// The rest of a word that starts with a letter in a group, e.g. `\textbf{R}einforcement` and `\lettrine{T}{hroughout}`.
fn is_rest(before: &str) -> bool {
    let group = before.strip_suffix("}{").or(before.strip_suffix('}'));
    let mut letters = group.unwrap_or_default().chars().rev();
    letters.next().is_some_and(char::is_alphabetic) && letters.next() == Some('{')
}
