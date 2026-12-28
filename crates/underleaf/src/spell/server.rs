use super::dictionary;
use super::rules::{Report, Speller, vocabulary};
use crate::{build, shield};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// How long a word at the cursor is left alone, since it may not be finished yet.
const PAUSE: Duration = Duration::from_secs(1);
const CORRECTIONS: usize = 5;

pub type Look = fn(&str) -> Option<Vec<String>>;

struct Document {
    text: String,
    version: Value,
    cited: HashSet<String>,
    cursor: Option<usize>,
    checked: bool,
}

pub struct Server<Out> {
    speller: Speller<Look>,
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
    let mut server = Server::new(dictionary::look, std::io::stdout());
    let mut wait = Duration::MAX;
    loop {
        match messages.recv_timeout(wait) {
            Ok(message) => {
                server.receive(&message);
                wait = Duration::ZERO;
            }
            Err(RecvTimeoutError::Timeout) => {
                if wait == PAUSE {
                    server.settle();
                }
                wait = if server.publish() { PAUSE } else { Duration::MAX };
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

impl<Out: Write> Server<Out> {
    pub fn new(look: Look, out: Out) -> Self {
        Self { speller: Speller::new(look), open: HashMap::new(), out }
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
            } }),
            "textDocument/codeAction" => actions(params),
            _ => Value::Null,
        };
        self.send(json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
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

    /// Sends the reports of every text that changed, and returns whether a word at the cursor was left out.
    pub fn publish(&mut self) -> bool {
        let changed: Vec<String> = self.open.iter().filter(|(_, document)| !document.checked).map(|(uri, _)| uri.clone()).collect();
        for uri in changed {
            let Some(document) = self.open.get_mut(&uri) else { continue };
            document.checked = true;
            let speller = &mut self.speller;
            let Some(mut reports) = shield::run(|| speller.check(&document.text, &document.cited)) else { continue };
            let all = reports.len();
            reports.retain(|report| !document.cursor.is_some_and(|at| report.place.start < at && at <= report.place.end));
            if reports.len() == all {
                document.cursor = None;
            }
            let (diagnostics, version) = (diagnostics(&document.text, &reports), document.version.clone());
            self.tell(&uri, &version, diagnostics);
        }
        self.open.values().any(|document| document.cursor.is_some())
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

fn diagnostics(text: &str, reports: &[Report]) -> Vec<Value> {
    let (mut line, mut start, mut seen) = (0, 0, 0);
    let mut position = |at: usize| {
        line += text[seen..at].matches('\n').count();
        start = text[seen..at].rfind('\n').map_or(start, |end| seen + end + 1);
        seen = at;
        json!({ "line": line, "character": build::utf16(&text[start..at]) })
    };
    let diagnostic = |report: &Report| {
        json!({
            "range": { "start": position(report.place.start), "end": position(report.place.end) },
            "severity": 3,
            "source": "spelling",
            "message": format!("\"{}\" is not in the dictionary.", report.word),
            "data": report.corrections.iter().take(CORRECTIONS).collect::<Vec<_>>(),
        })
    };
    reports.iter().map(diagnostic).collect()
}

fn actions(params: &Value) -> Value {
    let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
    let mut actions = Vec::new();
    for diagnostic in params["context"]["diagnostics"].as_array().into_iter().flatten() {
        for correction in diagnostic["data"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            actions.push(json!({
                "title": format!("Replace with \"{correction}\""),
                "kind": "quickfix",
                "diagnostics": [diagnostic],
                "edit": { "changes": { uri: [{ "range": diagnostic["range"], "newText": correction }] } },
            }));
        }
    }
    Value::Array(actions)
}
