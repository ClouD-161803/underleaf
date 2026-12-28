use super::sentences::Sentence;
use std::collections::HashMap;
use std::ops::Range;

const FORMS: &[[&str; 2]] = &[["is", "are"], ["was", "were"], ["has", "have"], ["does", "do"]];

/// An error in a part of a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub part: Range<usize>,
    pub message: String,
    pub corrections: Vec<String>,
}

pub struct Grammar<Check> {
    check: Check,
    read: HashMap<String, Vec<Fault>>,
}

/// Whether only the number of a word is corrected, e.g. `have` to `has`.
fn is_number(one: &str, two: &str) -> bool {
    let plural = |one: &str, two: &str| one.strip_suffix('s').is_some_and(|stem| stem == two || stem.strip_suffix('e') == Some(two));
    let (one, two) = (one.to_lowercase(), two.to_lowercase());
    let two_forms = FORMS.iter().any(|forms| forms.contains(&one.as_str()) && forms.contains(&two.as_str()));
    two_forms || plural(&one, &two) || plural(&two, &one)
}

/// Whether an error is still one for any math or citation in place of the stand-ins, and for any start of a sentence
/// that was cut.
fn is_certain(sentence: &Sentence, fault: &Fault) -> bool {
    let Range { start, end } = fault.part;
    let word = &sentence.text[start..end];
    let is_article = matches!(word, "a" | "an");
    let is_doubled = word.split_once(' ').is_some_and(|(one, two)| one.eq_ignore_ascii_case(two));
    let is_beside = sentence.has_stand_in(start.saturating_sub(2)..end + 2);
    let depends = |correction: &String| {
        is_number(word, correction) && sentence.has_stand_in(0..end + 2)
            || is_beside && (is_article || correction.contains(' '))
    };
    // Correct words that macOS reports, e.g. the noun of statistics as a verb, and "the method we use" as a passive.
    let next = &sentence.text[end..];
    let is_misread = match word {
        "mean" | "we" | "come" | "theses" => true,
        "a" => next.starts_with(" and ") || next.starts_with(" pre-"),
        "can not" => next.starts_with(" only"),
        _ => false,
    };
    !is_misread
        && !sentence.has_stand_in(start..end)
        && (is_article || is_doubled || !sentence.is_cut())
        && !fault.corrections.iter().any(depends)
}

impl<Check: Fn(&str) -> Vec<Fault>> Grammar<Check> {
    pub fn new(check: Check) -> Self {
        Self { check, read: HashMap::new() }
    }

    /// Checks a sentence, and returns whether an error was found.
    pub fn read(&mut self, text: String) -> bool {
        // macOS finds nothing in a sentence without a capital, e.g. in the text after a displayed equation.
        let mut whole = text.clone();
        if let Some(first) = whole.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let mut faults = (self.check)(&whole);
        faults.retain(|fault| fault.part.start > 0 || whole == text);
        let found = !faults.is_empty();
        self.read.insert(text, faults);
        found
    }

    /// The errors of a sentence, and `None` when it was not read yet.
    pub fn faults<'a>(&'a self, sentence: &'a Sentence) -> Option<impl Iterator<Item = &'a Fault>> {
        Some(self.read.get(&sentence.text)?.iter().filter(|fault| is_certain(sentence, fault)))
    }
}
