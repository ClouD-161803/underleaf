use super::rules::{Speller, vocabulary};
use super::server::{Look, Server, edited};
use serde_json::{Value, json};
use std::collections::HashSet;

const KNOWN: &str = "a all and case convergence converges flow four however interactive is known method of one partial tests the then \
    this three till tide tides two until value with";

/// A dictionary of `KNOWN`, where a word is guessed when one is given for it here.
fn look(word: &str) -> Option<Vec<String>> {
    let known = |word: &str| KNOWN.split_whitespace().any(|known| known == word);
    let low = word.to_lowercase();
    let cased = word == low || word.chars().skip(1).all(char::is_lowercase) || word == word.to_uppercase();
    if cased && known(low.trim_end_matches("'s")) || matches!(word, "Erdős" | "Coriolis" | "naïve") {
        return None;
    }
    let guesses: &[&str] = match word {
        "convergance" => &["convergence", "conversance"],
        "convurgance" => &["convergence"],
        "corilois" => &["Coriolis"],
        "CONVERGANCE" => &["CONVERGENCE"],
        "HOwever" => &["However"],
        "convergance's" => &["convergence's"],
        "partialy" => &["partially"],
        "untill" => &["until", "until l"],
        "ofthe" => &["of the", "oft he"],
        "softmax" => &["soft max", "sofa ax", "softman"],
        "Hillbert" => &["Hilbert"],
        "NRHOs" => &["NRHO"],
        "CasADi" => &["Casado"],
        "Qwortz" => &["Quartz"],
        "tidse" => &["tides"],
        "tes" => &["test"],
        "x2y" => &["xy"],
        _ => &[],
    };
    Some(guesses.iter().map(|guess| guess.to_string()).collect())
}

fn found(text: &str, cited: &[&str]) -> Vec<(String, Vec<String>)> {
    let cited: HashSet<String> = cited.iter().map(|word| word.to_string()).collect();
    let reports = Speller::new(look).check(text, &cited);
    reports.into_iter().map(|report| (report.word, report.corrections)).collect()
}

fn words(text: &str) -> Vec<String> {
    found(text, &[]).into_iter().map(|(word, _)| word).collect()
}

#[test]
fn a_word_near_a_guess_is_reported() {
    let [(word, corrections)] = &found("The convergance is known.", &[])[..] else { panic!() };
    assert_eq!(word, "convergance");
    assert_eq!(corrections, &["convergence", "conversance"]);
    assert_eq!(words("The convergance's value"), ["convergance's"]);
    assert_eq!(words("The convurgance of Qwortz is known. The x2y case."), ["convurgance"]);
}

#[test]
fn two_capitals_are_reported_and_acronyms_are_not() {
    assert_eq!(found("HOwever, NRHOs and CasADi converges.", &[]), [("HOwever".into(), vec!["However".into()])]);
    assert_eq!(words("CONVERGANCE"), ["CONVERGANCE"]);
}

#[test]
fn a_closed_prefix_is_a_word_unless_a_commoner_word_is_near() {
    assert_eq!(words("A noninteractive multimethod."), [""; 0]);
    assert_eq!(words("This is untill then."), [""; 0]);
    let [(word, corrections)] = &found("until one, untill two, until three", &[])[..] else { panic!() };
    assert_eq!((word.as_str(), corrections[0].as_str()), ("untill", "until"));
}

#[test]
fn joined_words_are_split_when_the_paper_has_both() {
    let [(word, corrections)] = &found("one of all, the value ofthe flow", &[])[..] else { panic!() };
    assert_eq!((word.as_str(), corrections[0].as_str()), ("ofthe", "of the"));
    let [(word, corrections)] = &found("one with this, thiswith", &[])[..] else { panic!() };
    assert_eq!((word.as_str(), corrections[0].as_str()), ("thiswith", "this with"));
    assert_eq!(words("The softmax method"), ["softmax"]);
    assert_eq!(found("one with $m$, withm", &[]), []);
    let [(word, corrections)] = &found("a tide, atide", &[])[..] else { panic!() };
    assert_eq!((word.as_str(), corrections[0].as_str()), ("atide", "a tide"));
}

#[test]
fn a_word_one_edit_from_a_commoner_word_is_reported_in_its_case() {
    let text = "Qwortzian Qwortzian Qwortzian, QWORTZIAM, qwortzias";
    let reports = found(text, &[]);
    assert_eq!(reports[0], ("QWORTZIAM".into(), vec!["QWORTZIAN".into()]));
    assert_eq!(reports[1], ("qwortzias".into(), vec!["qwortzian".into()]));
    assert_eq!(found(text, &["qwortziam", "qwortzias"]), []);
    assert_eq!(found("Qwortzian Qwortzian Qwortziam's", &[]), [("Qwortziam's".into(), vec!["Qwortzian's".into()])]);
    assert_eq!(found("Coriolis Coriolis corilois", &[]), [("corilois".into(), vec!["Coriolis".into()])]);
    assert_eq!(found("partial partial partialy", &[]), [("partialy".into(), vec!["partially".into()])]);
    assert_eq!(words("Qwortzian Qwortzian qwortzians"), [""; 0]);
    assert_eq!(words("Qwortzian Qwortziam"), [""; 0]);
}

#[test]
fn a_repeated_or_cited_near_miss_is_reported_once() {
    assert_eq!(words("softmax softmax"), ["softmax"; 2]);
    assert_eq!(words("softmax softmax softmax softmax"), ["softmax"]);
    assert_eq!(words("Hillbert Hillbert Hillbert"), [""; 0]);
    assert_eq!(words("tes tes tes"), [""; 0]);
    assert_eq!(found("Hillbert", &["hillbert"]), []);
    assert_eq!(found("softmax softmax", &["softmax"]).len(), 1);
}

#[test]
fn accents_code_and_parts_of_a_word_are_read_as_printed() {
    let text = "Erd\\H{o}s and na\\\"{\\i}ve \\texttt{convergance} $convergance$ con\\-ver\\-gence two-convergance/one";
    let reports = Speller::new(look).check(text, &HashSet::new());
    let [report] = &reports[..] else { panic!("{reports:?}") };
    assert_eq!((report.word.as_str(), &text[report.place.clone()]), ("convergance", "convergance"));
    assert_eq!(report.place.end, text.len() - "/one".len());
    let reports = Speller::new(look).check("one-c\\'onvergance", &HashSet::new());
    assert_eq!(reports, []);
}

#[test]
fn a_name_is_counted_as_it_is_printed() {
    assert_eq!(words("Petrovi\\'c and Petrovi\\'c, M\\o{}ller and na\\\"\\i{}ve"), [""; 0]);
    assert_eq!(vocabulary("{H{\\\"o}lder's \\'{E}tale {\\L}ojasiewicz}"), ["hölder", "étale", "łojasiewicz"]);
}

#[test]
fn keys_and_preambles_and_words_with_an_initial_are_left_out() {
    assert_eq!(words("\\gls{tidse} \\secref*{sec:tidse} \\cref[tidse]{tidse} \\addcontentsline{tidse}{one}{two}"), [""; 0]);
    assert_eq!(words("\\hyperlink{one}{tidse} \\textcolor{red}{tidse}"), ["tidse"; 2]);
    assert_eq!(words("\\textbf{S}tidse \\lettrine{S}{tidse}"), [""; 0]);
    assert_eq!(words("% \\usepackage{a}\ntidse"), ["tidse"]);
    assert_eq!(words("  \\usepackage{a}\ntidse"), [""; 0]);
}

fn server() -> Server<Vec<u8>> {
    Server::new(look as Look, Vec::new())
}

fn sent(server: &mut Server<Vec<u8>>) -> Vec<Value> {
    let out = String::from_utf8(std::mem::take(&mut server.out)).unwrap();
    out.split("Content-Length: ").skip(1).map(|message| serde_json::from_str(message.split_once("\r\n\r\n").unwrap().1).unwrap()).collect()
}

fn tell(server: &mut Server<Vec<u8>>, method: &str, params: Value) -> Vec<Value> {
    server.receive(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    sent(server)
}

fn open(server: &mut Server<Vec<u8>>, name: &str, text: &str) {
    let document = json!({ "uri": format!("file:///none/{name}"), "version": 1, "text": text });
    assert_eq!(tell(server, "textDocument/didOpen", json!({ "textDocument": document })), [Value::Null; 0]);
}

fn change(server: &mut Server<Vec<u8>>, version: i32, text: &str) {
    let params = json!({ "textDocument": { "uri": "file:///none/a.tex", "version": version }, "contentChanges": [{ "text": text }] });
    assert_eq!(tell(server, "textDocument/didChange", params), [Value::Null; 0]);
}

fn reported(message: &Value) -> Vec<&str> {
    let diagnostics = message["params"]["diagnostics"].as_array().unwrap();
    diagnostics.iter().map(|diagnostic| diagnostic["message"].as_str().unwrap().split('"').nth(1).unwrap()).collect()
}

#[test]
fn a_report_has_its_place_in_utf16_and_its_corrections() {
    let mut server = server();
    open(&mut server, "a.tex", "one\n\u{1d44e} Erdős convergance\n\ntidse");
    assert!(!server.publish());
    let messages = sent(&mut server);
    let [message] = &messages[..] else { panic!("{messages:?}") };
    let diagnostics = message["params"]["diagnostics"].as_array().unwrap();
    let place = |line, start, end| json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": end } });
    assert_eq!((&diagnostics[0]["range"], &diagnostics[1]["range"]), (&place(1, 9, 20), &place(3, 0, 5)));
    assert_eq!((&message["params"]["version"], &diagnostics[0]["severity"]), (&json!(1), &json!(3)));
    let params = json!({ "textDocument": { "uri": "file:///none/a.tex" }, "context": { "diagnostics": [diagnostics[0]] } });
    server.receive(&json!({ "jsonrpc": "2.0", "id": 7, "method": "textDocument/codeAction", "params": params }));
    let answer = &sent(&mut server)[0];
    let first = &answer["result"][0];
    assert_eq!((&answer["id"], &first["title"]), (&json!(7), &json!("Replace with \"convergence\"")));
    let edit = json!({ "range": place(1, 9, 20), "newText": "convergence" });
    assert_eq!(first["edit"]["changes"]["file:///none/a.tex"], json!([edit]));
}

#[test]
fn a_word_at_the_cursor_is_reported_after_a_pause() {
    let mut server = server();
    open(&mut server, "a.tex", "tidse one");
    assert!(!server.publish());
    assert_eq!(reported(&sent(&mut server)[0]), ["tidse"]);
    change(&mut server, 2, "tidse one convergance");
    assert!(server.publish());
    assert_eq!(reported(&sent(&mut server)[0]), ["tidse"]);
    assert!(server.publish());
    assert_eq!(sent(&mut server), [Value::Null; 0]);
    server.settle();
    assert!(!server.publish());
    assert_eq!(reported(&sent(&mut server)[0]), ["tidse", "convergance"]);
    change(&mut server, 3, "tidse one convergance ");
    assert!(!server.publish());
    let message = &sent(&mut server)[0];
    assert_eq!((reported(message), &message["params"]["version"]), (vec!["tidse", "convergance"], &json!(3)));
}

#[test]
fn only_the_newest_text_of_a_tex_file_is_checked_until_it_is_closed() {
    let mut server = server();
    open(&mut server, "a.sty", "convergance");
    assert!(!server.publish());
    assert_eq!(sent(&mut server), [Value::Null; 0]);
    open(&mut server, "a.tex", "convergance one");
    change(&mut server, 2, "convergance tidse one");
    server.publish();
    let messages = sent(&mut server);
    assert_eq!((messages.len(), &messages[0]["params"]["version"]), (1, &json!(2)));
    let closed = tell(&mut server, "textDocument/didClose", json!({ "textDocument": { "uri": "file:///none/a.tex" } }));
    assert_eq!(reported(&closed[0]), [""; 0]);
}

#[test]
fn the_end_of_an_edit_is_found() {
    assert_eq!(edited("one two", "one twos"), 8);
    assert_eq!(edited("one\ntwo", "one\nfour\ntwo"), 8);
    assert_eq!(edited("aa b", "aaa b"), 1);
    assert_eq!(edited("one two", "one tw"), 6);
    assert_eq!(edited("", ""), 0);
}
