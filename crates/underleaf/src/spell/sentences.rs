use crate::build::end_of_false;
use crate::tex::lexer::{environment, inline_verbatim, is_verbatim_env, read_command_name, skip_group, skip_ws, takes_key};
use crate::tex::{decode, prose};
use std::collections::HashMap;
use std::ops::Range;

const NAME: &str = "x";
const RELATION: &str = "x = 1";
const EQUATION: &str = "x = 1.";
const KEY: &str = "[1]";
const LONG: usize = 16;
const RELATIONS: &[&str] = &[
    "le", "leq", "ge", "geq", "ne", "neq", "in", "notin", "approx", "sim", "to", "ll", "gg", "subset", "subseteq",
    "coloneqq",
];
/// Commands with a text that is not in the sentence around it.
const APART: &[&str] = &[
    "footnote", "footnotetext", "marginpar", "caption", "subcaption", "title", "part", "chapter", "section",
    "subsection", "subsubsection", "paragraph", "subparagraph",
];
const UNPRINTED: &[&str] = &[
    "-", "/", "!", "@", "label", "index", "nocite", "vspace", "hspace", "phantom", "hphantom", "vphantom", "color",
    "noindent", "centering", "protect", "xspace", "allowbreak", "linebreak", "tiny", "scriptsize", "footnotesize",
    "small", "normalsize", "large", "Large", "bfseries", "itshape", "em", "it", "bf", "fi",
];

/// A sentence as it is printed, where a stand-in is written for math, a citation, a reference, or an unknown command.
#[derive(Debug, Default)]
pub struct Sentence {
    pub text: String,
    pieces: Vec<Piece>,
    has_word: bool,
    is_cut: bool,
}

#[derive(Debug)]
struct Piece {
    end: usize,
    place: Range<usize>,
    stands_in: bool,
}

impl Sentence {
    /// The pieces of a part of the text, with their places in the text.
    fn pieces(&self, part: Range<usize>) -> impl Iterator<Item = (usize, &Piece)> {
        let starts = std::iter::once(0).chain(self.pieces.iter().map(|piece| piece.end));
        starts.zip(&self.pieces).filter(move |(start, piece)| *start < part.end && part.start < piece.end)
    }

    /// The place in the source of a part of the text.
    pub fn place(&self, part: Range<usize>) -> Range<usize> {
        // A piece as long as its source is printed as it is written, byte for byte.
        let mut places = self.pieces(part.clone()).map(|(at, Piece { end, place, .. })| match end - at == place.len() {
            true => place.start + part.start.saturating_sub(at)..place.end - end.saturating_sub(part.end),
            false => place.clone(),
        });
        let first = places.next().unwrap_or_default();
        first.start..places.last().map_or(first.end, |last| last.end)
    }

    pub fn has_stand_in(&self, part: Range<usize>) -> bool {
        self.pieces(part).any(|(_, piece)| piece.stands_in)
    }

    /// Whether the start of the sentence can be missing, e.g. in the text after a displayed equation.
    pub fn is_cut(&self) -> bool {
        self.is_cut || self.text.starts_with(char::is_lowercase)
    }

    /// Whether the last word can be an initial or an abbreviation, after which macOS starts a new sentence as well.
    fn is_abbreviated(&self) -> bool {
        let word = self.text.trim_end_matches('.').rsplit([' ', '(']).next().unwrap_or_default();
        word.contains('.') || word.len() < 5 && word.starts_with(char::is_uppercase) || matches!(word, "vs" | "approx")
    }

    fn has_ended(&self) -> bool {
        let closed = |c: char| matches!(c, ')' | ']' | '\'' | '"' | '\u{2019}' | '\u{201d}');
        self.text.trim_end_matches(closed).ends_with(['.', '?', '!'])
    }

    /// Whether a sentence is at a mark after which it is better read in two parts. macOS finds nothing in a sentence
    /// of more than about 40 words and marks.
    fn is_long(&self) -> bool {
        self.text.ends_with([',', ';', ':']) && self.text.matches(' ').count() > LONG
    }

    fn push(&mut self, text: &str, place: Range<usize>, stands_in: bool) {
        self.text.push_str(text);
        self.pieces.push(Piece { end: self.text.len(), place, stands_in });
    }
}

struct Reader<'a> {
    text: &'a str,
    now: Sentence,
    space: Option<Range<usize>>,
    around: Vec<(usize, Sentence)>,
    depth: usize,
    done: Vec<Sentence>,
    switches: HashMap<usize, Option<usize>>,
}

/// The sentences in the text of a source.
pub fn sentences(text: &str) -> Vec<Sentence> {
    const BODY: &str = "\\begin{document}";
    let mut reader = Reader {
        text,
        now: Sentence::default(),
        space: None,
        around: Vec::new(),
        depth: 0,
        done: Vec::new(),
        switches: HashMap::new(),
    };
    let mut from = text.find(BODY).map_or(0, |at| at + BODY.len());
    for word in prose(text) {
        reader.between(from, word.start);
        from = word.end;
        reader.push(&decode(&text[word.clone()]), word, false);
        reader.now.has_word = true;
    }
    reader.between(from, text.len());
    reader.finish();
    while let Some((_, around)) = reader.around.pop() {
        reader.now = around;
        reader.finish();
    }
    reader.done
}

fn stand_in(math: &str) -> &'static str {
    let (bytes, mut depth, mut i) = (math.as_bytes(), 0usize, 0);
    while i < bytes.len() {
        let relation = match bytes[i] {
            b'\\' => {
                let (name, end) = read_command_name(bytes, i);
                i = end - 1;
                RELATIONS.contains(&name)
            }
            byte => {
                depth = (depth + usize::from(byte == b'{')).saturating_sub(usize::from(byte == b'}'));
                matches!(byte, b'=' | b'<' | b'>')
            }
        };
        if relation && depth == 0 {
            return RELATION;
        }
        i += 1;
    }
    NAME
}

impl Reader<'_> {
    fn push(&mut self, text: &str, place: Range<usize>, stands_in: bool) {
        if let Some(space) = self.space.take()
            && !self.now.text.is_empty()
        {
            // A point before a citation or a reference is in an abbreviation, e.g. in `Fig.~\ref{orbit}`.
            if self.now.has_ended() && text != KEY && !text.starts_with(char::is_lowercase) {
                let is_cut = self.now.is_abbreviated();
                self.finish();
                self.now.is_cut = is_cut;
            } else if self.now.is_long() {
                self.finish_early(space.start);
                self.now.is_cut = true;
            } else {
                self.now.push(" ", space, false);
            }
        }
        self.now.push(text, place, stands_in);
    }

    fn finish(&mut self) {
        self.space = None;
        let sentence = std::mem::take(&mut self.now);
        if sentence.has_word {
            self.done.push(sentence);
        }
    }

    /// Ends a sentence before its point, e.g. at a displayed equation, with an equation and a point, since macOS finds
    /// nothing in a sentence without a point.
    fn finish_early(&mut self, at: usize) {
        if self.now.has_word && !self.now.has_ended() {
            self.now.push(" ", at..at, false);
            self.now.push(EQUATION, at..at, true);
        }
        self.finish();
    }

    /// Reads the source between two words, in which are marks, spaces, math, and commands.
    fn between(&mut self, from: usize, to: usize) {
        let text = &self.text[..to];
        let mut i = from;
        while let Some(c) = text[i.min(to)..].chars().next() {
            let rest = &text[i..];
            i = match c {
                '\\' => self.command(text, i),
                '%' => i + rest.find('\n').unwrap_or(rest.len()),
                '~' => {
                    self.space = Some(i..i + 1);
                    i + 1
                }
                '$' if rest.starts_with("$$") => {
                    self.finish_early(i);
                    i + 2
                }
                '$' => {
                    let mut end = i + 1;
                    while end < to && text.as_bytes()[end] != b'$' {
                        end += 1 + usize::from(text.as_bytes()[end] == b'\\');
                    }
                    self.math(i + 1, end, end + 1, to)
                }
                '{' => {
                    self.depth += 1;
                    i + 1
                }
                '}' => {
                    self.depth = self.depth.saturating_sub(1);
                    if let Some((_, around)) = self.around.pop_if(|(depth, _)| *depth == self.depth) {
                        self.finish();
                        self.now = around;
                    }
                    i + 1
                }
                _ if c.is_whitespace() => {
                    let end = to - rest.trim_start().len();
                    if text[i..end].matches('\n').count() > 1 {
                        self.finish();
                    } else {
                        self.space = Some(i..end);
                    }
                    end
                }
                _ => {
                    let marks = [("---", "\u{2014}"), ("--", "\u{2013}"), ("``", "\u{201c}"), ("''", "\u{201d}")];
                    let same = &rest[..c.len_utf8()];
                    let (source, printed) = marks.into_iter().find(|(source, _)| rest.starts_with(source)).unwrap_or((same, same));
                    self.push(printed, i..i + source.len(), false);
                    i + source.len()
                }
            };
        }
    }

    fn math(&mut self, start: usize, end: usize, after: usize, to: usize) -> usize {
        let (end, after) = (end.min(to), after.min(to));
        self.push(stand_in(self.text.get(start..end).unwrap_or_default()), start - 1..after, true);
        after
    }

    fn command(&mut self, text: &str, at: usize) -> usize {
        let bytes = text.as_bytes();
        let (name, after) = read_command_name(bytes, at);
        if let Some(end) = inline_verbatim(text, name, after) {
            self.push(NAME, at..end, true);
            return end;
        }
        let mut end = after + usize::from(bytes.get(after) == Some(&b'*'));
        // The arguments without a word, since the next word is after `text`.
        let source = self.text.as_bytes();
        let closed = |end| {
            let group = |open, close| skip_group(source, end, open, close).filter(|end| *end <= text.len());
            group(b'[', b']').or_else(|| group(b'{', b'}'))
        };
        match name {
            "%" | "&" | "#" | "$" | "_" | "{" | "}" => {
                self.push(name, at..after, false);
                return after;
            }
            "(" => {
                let close = text[after..].find("\\)").map_or(text.len(), |close| after + close);
                return self.math(after, close, close + 2, text.len());
            }
            "[" | "]" => {
                self.finish_early(at);
                return after;
            }
            "iffalse" => return end_of_false(text, after, &mut self.switches).unwrap_or(after),
            _ => {}
        }
        while let Some(next) = closed(end) {
            end = next;
        }
        let has_text = bytes.get(skip_ws(bytes, end)) == Some(&b'{');
        match name {
            "begin" => {
                self.finish_early(at);
                if let Some((name, start)) = environment(text, after).filter(|(name, _)| is_verbatim_env(name)) {
                    return text[start..].find(&format!("\\end{{{name}}}")).map_or(text.len(), |close| start + close);
                }
            }
            "else" => {
                self.finish();
                self.now.is_cut = true;
            }
            "end" | "\\" | "par" | "newline" | "item" => self.finish(),
            " " | "," | ";" | ":" | "quad" | "qquad" | "\n" => self.space = Some(at..after),
            "dots" | "ldots" => self.push("\u{2026}", at..after, false),
            _ if APART.contains(&name) => {
                if !matches!(name, "footnote" | "footnotetext" | "marginpar") {
                    self.finish();
                }
                if has_text {
                    self.around.push((self.depth, std::mem::take(&mut self.now)));
                }
            }
            _ if has_text || UNPRINTED.contains(&name) || name.starts_with("if") => {}
            _ => self.push(if takes_key(name) { KEY } else { NAME }, at..end, true),
        }
        end
    }
}
