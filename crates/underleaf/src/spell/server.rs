use super::dictionary;
use super::grammar::{Fault, Grammar};
use super::rules::{Speller, stem, vocabulary};
use super::sentences::sentences;
use crate::{build, shield};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How long a word or a sentence at the cursor is left alone, since it may not be finished yet.
const PAUSE: Duration = Duration::from_secs(1);
const CORRECTIONS: usize = 5;
const LEARN: &str = "underleaf.learn";

pub type Look = fn(&str) -> Option<Vec<String>>;
pub type Learn = fn(&str);
pub type Check = fn(&str) -> Vec<Fault>;

struct Document {
    text: String,
    version: Value,
    cited: HashSet<String>,
    cursor: Option<usize>,
    checked: bool,
    unread: Vec<String>,
}

struct Underline {
    place: Range<usize>,
    source: &'static str,
    message: String,
    corrections: Vec<String>,
    word: Option<String>,
}

pub struct Server<Out> {
    speller: Speller<Look>,
    grammar: Grammar<Check>,
    learn: Learn,
    open: HashMap<String, Document>,
    pub out: Out,
}

pub fn serve() {
    let (sender, messages) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Some(message) = read(&mut input).filter(|message| message["method"] != "exit") {
            let _ = sender.send(message);
        }
        std::process::exit(0);
    });
    let mut server = Server::new(dictionary::look, dictionary::learn, dictionary::proofread, std::io::stdout());
    let (mut wait, mut last) = (Duration::MAX, Instant::now());
    loop {
        match messages.recv_timeout(wait) {
            Ok(message) => {
                server.receive(&message);
                (wait, last) = (Duration::ZERO, Instant::now());
            }
            Err(RecvTimeoutError::Timeout) => {
                if last.elapsed() >= PAUSE {
                    server.settle();
                }
                let waits = server.publish();
                wait = match server.read() {
                    true => Duration::ZERO,
                    false if waits => PAUSE.saturating_sub(last.elapsed()),
                    false => Duration::MAX,
                };
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn path_of(uri: &str) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    let mut rest = uri.strip_prefix("file://")?.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => {
                let digits = [rest.next()?, rest.next()?];
                u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
            }
            _ => byte,
        });
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

fn cited(uri: &str) -> HashSet<String> {
    let words = || {
        let root = build::find_root(&path_of(uri)?, None)?;
        let files = build::members(&root).into_iter().filter(|path| path.extension().is_some_and(|extension| extension == "bib"));
        Some(files.filter_map(|path| build::read(&path)).flat_map(|text| vocabulary(&text)).collect())
    };
    shield::run(words).flatten().unwrap_or_default()
}

/// The end of the edit between two texts, in the new text.
pub fn edited(old: &str, new: &str) -> usize {
    new.len() - old.bytes().rev().zip(new.bytes().rev()).take_while(|(old, new)| old == new).count()
}

impl Document {
    /// The misspelled words, and the errors of grammar in the sentences that were read. The other sentences are left
    /// to be read. Also returns whether a word or a sentence at the cursor was left out.
    fn check(&mut self, speller: &mut Speller<Look>, grammar: &Grammar<Check>) -> (Vec<Underline>, bool) {
        let mut left_out = false;
        let cursor = self.cursor;
        let mut at_cursor = |place: &Range<usize>| {
            let inside = cursor.is_some_and(|at| place.start < at && at <= place.end);
            left_out |= inside;
            inside
        };
        let mut underlines = Vec::new();
        for report in speller.check(&self.text, &self.cited) {
            if !at_cursor(&report.place) {
                let message = format!("\"{}\" is not in the dictionary.", report.word);
                underlines.push(Underline { place: report.place, source: "spelling", message, corrections: report.corrections, word: Some(report.word) });
            }
        }
        self.unread.clear();
        for sentence in sentences(&self.text) {
            let Some(faults) = grammar.faults(&sentence) else {
                if !at_cursor(&sentence.place(0..sentence.text.len())) {
                    self.unread.push(sentence.text);
                }
                continue;
            };
            underlines.extend(faults.filter_map(|fault| {
                let place = sentence.place(fault.part.clone());
                // A word beside itself in other markup is a name, e.g. in `width \emph{width}`.
                let is_plain = self.text[place.clone()].split_whitespace().eq(sentence.text[fault.part.clone()].split(' '));
                let (message, corrections) = (fault.message.clone(), fault.corrections.clone());
                is_plain.then_some(Underline { place, source: "grammar", message, corrections, word: None })
            }));
        }
        self.unread.reverse();
        (underlines, left_out)
    }
}

impl<Out: Write> Server<Out> {
    pub fn new(look: Look, learn: Learn, check: Check, out: Out) -> Self {
        Self { speller: Speller::new(look), grammar: Grammar::new(check), learn, open: HashMap::new(), out }
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{body}", body.len());
        let _ = self.out.flush();
    }

    pub fn receive(&mut self, message: &Value) {
        let (method, params) = (message["method"].as_str().unwrap_or_default(), &message["params"]);
        if message["id"].is_null() {
            return self.told(method, params);
        }
        let result = match method {
            "initialize" => json!({ "capabilities": {
                "textDocumentSync": { "openClose": true, "change": 1, "save": true },
                "codeActionProvider": { "codeActionKinds": ["quickfix"] },
                "executeCommandProvider": { "commands": [LEARN] },
            } }),
            "textDocument/codeAction" => actions(params),
            "workspace/executeCommand" if params["command"] == LEARN => {
                self.learn(params["arguments"][0].as_str().unwrap_or_default());
                Value::Null
            }
            _ => Value::Null,
        };
        self.send(json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
    }

    fn learn(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        (self.learn)(word);
        self.speller.learned(word);
        for document in self.open.values_mut() {
            document.checked = false;
        }
    }

    fn told(&mut self, method: &str, params: &Value) {
        let given = &params["textDocument"];
        let Some(uri) = given["uri"].as_str() else { return };
        let text = |value: &Value| value["text"].as_str().unwrap_or_default().to_string();
        match method {
            "textDocument/didOpen" if uri.ends_with(".tex") => {
                let document = Document {
                    text: text(given),
                    version: given["version"].clone(),
                    cited: cited(uri),
                    cursor: None,
                    checked: false,
                    unread: Vec::new(),
                };
                self.open.insert(uri.to_string(), document);
            }
            "textDocument/didChange" => {
                let Some(document) = self.open.get_mut(uri) else { return };
                let new = text(&params["contentChanges"][0]);
                document.cursor = Some(edited(&document.text, &new));
                document.text = new;
                document.version = given["version"].clone();
                document.checked = false;
            }
            "textDocument/didSave" => {
                let Some(document) = self.open.get_mut(uri) else { return };
                document.cited = cited(uri);
                document.checked = false;
            }
            "textDocument/didClose" => {
                if self.open.remove(uri).is_some() {
                    self.tell(uri, &Value::Null, Vec::new());
                }
            }
            _ => {}
        }
    }

    /// Sends the reports of every text that changed, and returns whether a word or a sentence at the cursor was left out.
    pub fn publish(&mut self) -> bool {
        let changed: Vec<String> = self.open.iter().filter(|(_, document)| !document.checked).map(|(uri, _)| uri.clone()).collect();
        for uri in changed {
            let Some(document) = self.open.get_mut(&uri) else { continue };
            document.checked = true;
            let (speller, grammar) = (&mut self.speller, &self.grammar);
            let Some((underlines, left_out)) = shield::run(|| document.check(speller, grammar)) else { continue };
            if !left_out {
                document.cursor = None;
            }
            let (diagnostics, version) = (diagnostics(&document.text, underlines), document.version.clone());
            self.tell(&uri, &version, diagnostics);
        }
        self.open.values().any(|document| document.cursor.is_some())
    }

    /// Checks the grammar of one sentence, and returns whether there was one that was not read yet. A paper is read
    /// one sentence at a time, so that an edit is answered in between.
    pub fn read(&mut self) -> bool {
        let Some(document) = self.open.values_mut().find(|document| !document.unread.is_empty()) else { return false };
        let sentence = document.unread.pop().unwrap_or_default();
        if shield::run(|| self.grammar.read(sentence)).unwrap_or_default() {
            document.checked = false;
        }
        true
    }

    pub fn settle(&mut self) {
        for document in self.open.values_mut().filter(|document| document.cursor.is_some()) {
            document.cursor = None;
            document.checked = false;
        }
    }

    fn tell(&mut self, uri: &str, version: &Value, diagnostics: Vec<Value>) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "version": version, "diagnostics": diagnostics },
        }));
    }
}

fn diagnostics(text: &str, mut underlines: Vec<Underline>) -> Vec<Value> {
    underlines.sort_by_key(|underline| underline.place.start);
    let (mut line, mut start) = (0, 0);
    let mut diagnostic = |underline: Underline| {
        let Range { start: from, end: to } = underline.place;
        let position = |at: usize| {
            let passed = &text[start..at];
            let begin = passed.rfind('\n').map_or(start, |end| start + end + 1);
            (line + passed.matches('\n').count(), begin, build::utf16(&text[begin..at]))
        };
        let (first, last) = (position(from), position(to));
        (line, start) = (first.0, first.1);
        json!({
            "range": {
                "start": { "line": first.0, "character": first.2 },
                "end": { "line": last.0, "character": last.2 },
            },
            "severity": 3,
            "source": underline.source,
            "message": underline.message,
            "data": { "corrections": underline.corrections.iter().take(CORRECTIONS).collect::<Vec<_>>(), "word": underline.word },
        })
    };
    underlines.into_iter().map(&mut diagnostic).collect()
}

fn actions(params: &Value) -> Value {
    let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
    let mut actions = Vec::new();
    for diagnostic in params["context"]["diagnostics"].as_array().into_iter().flatten() {
        for correction in diagnostic["data"]["corrections"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            actions.push(json!({
                "title": format!("Replace with \"{correction}\""),
                "kind": "quickfix",
                "diagnostics": [diagnostic],
                "edit": { "changes": { uri: [{ "range": diagnostic["range"], "newText": correction }] } },
            }));
        }
        if let Some(word) = diagnostic["data"]["word"].as_str() {
            let word = stem(word);
            actions.push(json!({
                "title": format!("Add \"{word}\" to the dictionary"),
                "kind": "quickfix",
                "diagnostics": [diagnostic],
                "command": { "title": "Add to dictionary", "command": LEARN, "arguments": [word] },
            }));
        }
    }
    Value::Array(actions)
}
