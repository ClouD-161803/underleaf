use super::words::{Word, words};
use crate::tex::with_accents;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

const PREFIXES: &[&str] = &[
    "non", "multi", "quasi", "semi", "sub", "super", "pre", "re", "un", "over", "under", "hyper", "inter", "intra",
    "micro", "macro", "pseudo", "anti", "co", "eigen", "geo", "bi", "tri", "poly", "auto", "meta", "trans", "ultra",
    "sur", "hetero", "homo", "post", "mis", "de", "dis", "self", "arc", "spatio", "extra",
];
const SMALL: &[&str] = &[
    "a", "an", "the", "of", "in", "to", "and", "is", "are", "be", "for", "with", "by", "on", "as", "at", "it", "we",
    "this", "that", "these", "from", "can", "or", "our", "not", "has", "have", "was", "were", "which", "its", "then",
    "than", "so", "if", "but", "when", "where", "each", "all",
];
const REPEATED: usize = 3;

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub place: Range<usize>,
    pub word: String,
    pub corrections: Vec<String>,
}

pub struct Speller<Look> {
    look: Look,
    seen: HashMap<String, Option<Vec<String>>>,
}

struct Paper<'a> {
    counts: HashMap<String, usize>,
    cited: &'a HashSet<String>,
    names: HashSet<String>,
}

enum Verdict {
    Right,
    Wrong(Vec<String>),
    WrongOnce(Vec<String>),
}

/// The words of a source or a bibliography in lowercase, code included.
pub fn vocabulary(text: &str) -> Vec<String> {
    let text = with_accents(text);
    let mut rest = text.as_str();
    std::iter::from_fn(move || {
        rest = &rest[rest.find(char::is_alphabetic)?..];
        let word;
        (word, rest) = rest.split_at(rest.find(|c: char| !c.is_alphabetic()).unwrap_or(rest.len()));
        rest = rest.strip_prefix("'s").or(rest.strip_prefix("\u{2019}s")).unwrap_or(rest);
        Some(word.to_lowercase())
    })
    .collect()
}

pub fn stem(word: &str) -> &str {
    word.strip_suffix("'s").or(word.strip_suffix("\u{2019}s")).unwrap_or(word)
}

fn length(word: &str) -> usize {
    word.chars().count()
}

fn is_one_word(guess: &str) -> bool {
    !guess.contains([' ', '-'])
}

/// The edits between two words, where a swap of neighbours is one edit.
fn distance(one: &str, two: &str) -> usize {
    let (one, two): (Vec<char>, Vec<char>) = (one.chars().collect(), two.chars().collect());
    let mut before = Vec::new();
    let mut last: Vec<usize> = (0..=two.len()).collect();
    for (i, a) in one.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, b) in two.iter().enumerate() {
            let mut edits = (last[j + 1] + 1).min(row[j] + 1).min(last[j] + usize::from(a != b));
            if i > 0 && j > 0 && *a == two[j - 1] && one[i - 1] == *b {
                edits = edits.min(before[j - 1] + 1);
            }
            row.push(edits);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[two.len()]
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
}

fn is_capitalized(word: &str) -> bool {
    word.starts_with(char::is_uppercase) && word.chars().any(char::is_lowercase)
}

fn is_initial(part: &str) -> bool {
    part.strip_suffix('.').is_some_and(|letter| length(letter) == 1 && letter.chars().all(char::is_uppercase))
}

/// Two capitals by mistake, e.g. `HOwever`.
fn starts_with_two_capitals(word: &str) -> bool {
    let (first, rest) = word.split_at_checked(2).unwrap_or(("", ""));
    first.len() == 2
        && first.bytes().all(|byte| byte.is_ascii_uppercase())
        && rest.len() >= 2
        && rest.bytes().all(|byte| byte.is_ascii_lowercase())
}

impl Paper<'_> {
    fn count(&self, word: &str) -> usize {
        self.counts.get(word).copied().unwrap_or(0)
    }

    /// Two words written without the space, e.g. `ofthe`.
    fn joined(&self, word: &str) -> Option<String> {
        let mut splits = word.char_indices().map(|(at, _)| word.split_at(at));
        let is_word = |part: &str| (part == "a" || length(part) > 1) && self.count(part) > 0;
        let (one, two) = splits.find(|(one, two)| {
            (SMALL.contains(one) || SMALL.contains(two)) && is_word(one) && is_word(two)
        })?;
        Some(format!("{one} {two}"))
    }

    /// The commonest word of the paper that is one edit away and is written more often, apart from a plural and from
    /// the adjective of an adverb, e.g. `partial` for `partialy`.
    fn commoner(&self, word: &str) -> Option<&str> {
        let plural = |one: &str, two: &str| one.strip_suffix('s') == Some(two);
        let (most, letters) = (self.count(word), length(word));
        let near = self.counts.iter().filter(|(other, count)| {
            **count > most
                && length(other) > 4
                && length(other).abs_diff(letters) <= 1
                && !plural(other, word)
                && !plural(word, other)
                && word.strip_suffix('y') != Some(other)
                && distance(word, other) == 1
        });
        near.max_by(|one, two| one.1.cmp(two.1).then(two.0.cmp(one.0))).map(|(other, _)| other.as_str())
    }
}

impl<Look: Fn(&str) -> Option<Vec<String>>> Speller<Look> {
    /// `look` gives the corrections of a word that is not in the dictionary, and `None` for a known word.
    pub fn new(look: Look) -> Self {
        Self { look, seen: HashMap::new() }
    }

    fn look(&mut self, word: &str) -> Option<Vec<String>> {
        if let Some(seen) = self.seen.get(word) {
            return seen.clone();
        }
        let found = (self.look)(word);
        self.seen.insert(word.to_string(), found.clone());
        found
    }

    fn knows(&mut self, word: &str) -> bool {
        self.look(word).is_none()
    }

    /// Forgets what the dictionary said about a word that was added to it.
    pub fn learned(&mut self, word: &str) {
        let low = word.to_lowercase();
        self.seen.retain(|seen, _| !seen.to_lowercase().contains(&low));
    }

    /// The parts of the names of people, in lowercase. A part stands beside another name, e.g. `Gabriel Melka`, after
    /// an initial, or in a chain of three, e.g. `Broyden--Fletcher--Goldfarb`. A name beside it is a word that is not
    /// known in lowercase, unlike `Gaussian`. `judge` leaves out a typo such as `Huricane Fiona`.
    fn names(&mut self, text: &str, words: &[Word]) -> HashSet<String> {
        let mut names = HashSet::new();
        for pair in words.windows(2) {
            let (one, two) = (stem(&pair[0].text), stem(&pair[1].text));
            let gap = &text[pair[0].place.end..pair[1].place.start];
            if !is_capitalized(two) || gap.contains("\n\n") {
                continue;
            }
            let mut parts = gap.split([' ', '~', '\n']).filter(|part| !part.is_empty()).peekable();
            let has_initial = gap != "--" && parts.peek().is_some();
            if gap.is_empty() || gap != "--" && !parts.all(is_initial) {
                continue;
            }
            if has_initial {
                names.insert(two.to_lowercase());
            }
            let is_chain = gap == "--"
                && (text[..pair[0].place.start].ends_with("--") || text[pair[1].place.end..].starts_with("--"));
            if is_capitalized(one) {
                for (word, other) in [(one, two), (two, one)] {
                    if !self.knows(word) && (is_chain || !self.knows(other) || !self.knows(&other.to_lowercase())) {
                        names.insert(word.to_lowercase());
                    }
                }
            }
        }
        names
    }

    /// The misspelled words of a source file, given the words in the bibliography of its paper.
    pub fn check(&mut self, text: &str, cited: &HashSet<String>) -> Vec<Report> {
        let words: Vec<Word> = words(text).collect();
        let mut paper = Paper { counts: HashMap::new(), cited, names: self.names(text, &words) };
        for word in vocabulary(text) {
            *paper.counts.entry(word).or_default() += 1;
        }
        let mut verdicts = HashMap::new();
        let mut reports = Vec::new();
        for word in words {
            let verdict = verdicts.entry(word.text.clone()).or_insert_with(|| self.judge(&word.text, &paper));
            let corrections = match verdict {
                Verdict::Right => continue,
                Verdict::Wrong(corrections) => corrections.clone(),
                Verdict::WrongOnce(corrections) => {
                    let corrections = std::mem::take(corrections);
                    *verdict = Verdict::Right;
                    corrections
                }
            };
            reports.push(Report { place: word.place, word: word.text, corrections });
        }
        reports
    }

    fn judge(&mut self, word: &str, paper: &Paper) -> Verdict {
        let Some(guesses) = self.look(word) else { return Verdict::Right };
        let wrong = |first: Option<String>| {
            let mut corrections: Vec<String> = Vec::new();
            for guess in first.iter().chain(&guesses) {
                if guess != word && !corrections.contains(guess) {
                    corrections.push(guess.clone());
                }
            }
            corrections
        };
        if starts_with_two_capitals(word) && self.knows(&capitalized(word)) {
            return Verdict::Wrong(wrong(Some(capitalized(word))));
        }
        let stem = stem(word);
        if word.chars().any(char::is_numeric) {
            return Verdict::Right;
        }
        let low = stem.to_lowercase();
        let count = paper.count(&low);
        let edits = |guess: &String| if is_one_word(guess) { distance(&low, &self::stem(guess).to_lowercase()) } else { usize::MAX };
        // A closed prefix with a known rest, e.g. `noninteractive`, unless it is a typo of a commoner word of the
        // paper, e.g. `untill`.
        let prefixed = PREFIXES.iter().any(|prefix| {
            low.starts_with(prefix)
                && stem.get(prefix.len()..).is_some_and(|rest| length(rest) >= 4 && self.knows(rest))
        });
        if prefixed && !guesses.iter().any(|guess| edits(guess) <= 1 && paper.count(&guess.to_lowercase()) > count) {
            return Verdict::Right;
        }
        // Acronyms and names in mixed case, e.g. `NRHOs` and `CasADi`.
        let capitals = stem.chars().filter(|c| c.is_uppercase()).count();
        if capitals >= 2 && (length(stem) <= 6 || stem.chars().any(char::is_lowercase)) {
            return Verdict::Right;
        }
        if low == stem
            && count < REPEATED
            && let Some(pair) = paper.joined(&low)
        {
            return Verdict::Wrong(wrong(Some(pair)));
        }
        let cited = paper.cited.contains(&low);
        let most = 1 + usize::from(length(&low) >= 9);
        let in_paper = guesses.iter().any(|guess| edits(guess) <= most && paper.count(&guess.to_lowercase()) > 0);
        let named = low != stem && paper.names.contains(&low) && !in_paper;
        if !cited && let Some(commoner) = paper.commoner(&low).filter(|commoner| !named || paper.names.contains(*commoner)) {
            let cased = if low == stem {
                commoner.to_string()
            } else if capitals >= 2 {
                commoner.to_uppercase()
            } else {
                capitalized(commoner)
            };
            let spelled = guesses.iter().find(|guess| guess.to_lowercase() == commoner).cloned();
            return Verdict::Wrong(wrong(Some(spelled.unwrap_or_else(|| cased + &word[stem.len()..]))));
        }
        let cited = cited || named;
        match guesses.iter().any(|guess| edits(guess) <= most) {
            true if count < REPEATED && !cited => Verdict::Wrong(wrong(None)),
            true if low == stem && length(stem) >= 5 => Verdict::WrongOnce(wrong(None)),
            _ => Verdict::Right,
        }
    }
}
