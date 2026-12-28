use super::grammar::{Fault, Grammar};
use super::rules::{Speller, vocabulary};
use super::sentences::sentences;
use super::server::{Check, Look, Server, edited};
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
        "Convergance" => &["Convergence"],
        "Beeson" => &["Benson"],
        "Sonal" => &["Sonar"],
        "Melka" => &["Milka"],
        "Kroneker" => &["Kronecker"],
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

#[test]
fn names_of_people_are_known_by_the_name_beside_them() {
    assert_eq!(words("Ryne Beeson, Sonal Bhatia and Gabriel\nMelka's method"), [""; 0]);
    assert_eq!(words("Beeson--Bhatia, and R.~A. Sonal"), [""; 0]);
    assert_eq!(words("Ryne Beeson and the Beeson method"), [""; 0]);
    assert_eq!(words("The Beeson method. Four Sonal tests, known Melka"), ["Beeson", "Sonal", "Melka"]);
    assert_eq!(words("All Kroneker tests. Known Kroneker"), ["Kroneker"; 2]);
    assert_eq!(words("Ryne\n\nBeeson, Bhatia, Sonal, beeson Melka"), ["Beeson", "Sonal", "Melka"]);
    assert_eq!(words("Ryne Beeson Beeson Beesom"), ["Beesom"]);
    assert_eq!(words("Beeson--Four--Tests, and Ryne Melka of melkas melkas"), [""; 0]);
    assert_eq!(words("Convergance Bhatia"), [""; 0]);
    assert_eq!(words("Convergance Bhatia, the convergence"), ["Convergance"]);
}

#[test]
fn addresses_and_files_are_left_out() {
    assert_eq!(words("\\ead{tidse@tidse.one} .tidse/one"), [""; 0]);
    assert_eq!(words("\\href{https://one.two/tidse-one/tes}{tidse-one/tes} one"), [""; 0]);
    assert_eq!(words("\\href{https://one.two/tes}{the tidse} one tidse"), ["tidse"; 2]);
}

const FAULTS: &[(&str, &str)] = &[
    ("the the", "the"), ("then", "than"), ("have", "has"), ("do", "does"), ("provides", "provide"), ("an", "a"),
    ("small", "a small"), ("were", "we're"), ("we", "were"), ("mean", "means"), ("theses", "these"), ("can not", "cannot"),
    ("a", "an"), ("come", "comes"),
];

/// A checker of grammar, for which the words on the left in `FAULTS` are always errors.
fn check(sentence: &str) -> Vec<Fault> {
    let words = |wrong: &str| {
        let padded = format!(" {} ", sentence.replace([',', '.'], " "));
        padded.find(&format!(" {wrong} "))
    };
    let faults = FAULTS.iter().filter_map(|(wrong, right)| {
        let start = words(wrong)?;
        let message = format!("\"{wrong}\" is wrong.");
        Some(Fault { part: start..start + wrong.len(), message, corrections: vec![right.to_string()] })
    });
    faults.collect()
}

fn read(text: &str) -> Vec<String> {
    sentences(text).into_iter().map(|sentence| sentence.text).collect()
}

fn faults(text: &str) -> Vec<&str> {
    let mut grammar = Grammar::new(check);
    let sentences = sentences(text);
    sentences.iter().for_each(|sentence| {
        assert!(grammar.faults(sentence).is_none());
        grammar.read(sentence.text.clone());
    });
    let places = sentences.iter().flat_map(|sentence| {
        grammar.faults(sentence).unwrap().map(|fault| sentence.place(fault.part.clone())).collect::<Vec<_>>()
    });
    places.map(|place| &text[place]).collect()
}

#[test]
fn a_sentence_is_read_as_it_is_printed() {
    let text = r#"The \emph{orbit} $x(t)$ of~\citet[p.~3]{a} is\label{b} na\"{\i}ve --- see Fig.~\ref{b}, \tool{} and \url{c.d}\%."#;
    assert_eq!(read(text), ["The orbit x of [1] is naïve \u{2014} see Fig. [1], x and x%."]);
    let text = r"If $a_{i=1} < b$, \(c_{i=1}\) and \verb|d e| ``are'' $e \le f$.";
    assert_eq!(read(text), ["If x = 1, x and x \u{201c}are\u{201d} x = 1."]);
    assert_eq!(read("One % two\n% three\nfour"), ["One four"]);
}

#[test]
fn a_text_is_split_into_sentences() {
    assert_eq!(read("One is (two.) Three, i.e. four, e.g. $X$? Five.\nSix"), ["One is (two.)", "Three, i.e. four, e.g. x?", "Five.", "Six"]);
    assert_eq!(read("One\n\ntwo \\\\ three \\item four"), ["One", "two", "three", "four"]);
    assert_eq!(read("One is\n\\begin{equation} a = 1. \\end{equation}\nwhere $$b$$ two \\[c\\] three."), ["One is x = 1.", "where x = 1.", "two x = 1.", "three."]);
    assert_eq!(read("\\section{One} Two\\footnote{Three {four}.} five \\caption{Six} seven"), ["One", "Three four.", "Two five", "Six", "seven"]);
    assert_eq!(read("One \\iffalse two \\fi three"), ["One three"]);
    assert_eq!(read("One \\ifshort two \\else three \\fi four"), ["One two", "three four"]);
    assert_eq!(read("\\section{\\label{a}One} two\\footnote{\\label{b}Three} four"), ["One", "Three", "two four"]);
    assert_eq!(read("One\n\\begin{verbatim}\ntwo $x\n\\end{verbatim}\nthree"), ["One x = 1.", "three"]);
    assert_eq!(read("\\documentclass{a}\n\\title{One}\n\\begin{document}\nTwo $a$\n\\end{document}\nthree"), ["Two x"]);
    assert_eq!(read("One\\footnote{Two"), ["Two", "One"]);
    let words = "one ".repeat(20);
    assert_eq!(read(&format!("One, two, {words}, three, four")), [format!("One, two, {words}, x = 1."), "three, four".to_owned()]);
}

#[test]
fn an_error_of_grammar_is_found_in_its_place_in_the_source() {
    assert_eq!(faults("One \\emph{the}\n the two. More then na\\\"{\\i}ve."), ["the}\n the", "then"]);
    assert_eq!(faults("Erd\\H{o}s and $x$ -- \\'{E}tale then"), ["then"]);
}

#[test]
fn an_error_that_depends_on_math_is_left_out() {
    assert_eq!(faults("Less then $x$"), ["then"]);
    assert_eq!(faults("See the the $x$"), ["the the"]);
    assert_eq!(faults("The $x$ have two."), [""; 0]);
    assert_eq!(faults("As \\citet{a} provides"), [""; 0]);
    assert_eq!(faults("This is an $x$."), [""; 0]);
    assert_eq!(faults("With $x$ small steps"), [""; 0]);
    assert_eq!(faults("The $x$ in the set do two."), [""; 0]);
    assert_eq!(faults("The orbits have two."), ["have"]);
}

#[test]
fn an_error_that_depends_on_a_cut_is_left_out() {
    assert_eq!(faults("$$a$$ and were the the two in an one."), ["the the", "an"]);
    assert_eq!(faults("$$a$$ then two."), [""; 0]);
    assert_eq!(faults("Then two and then three"), ["then"]);
    assert_eq!(faults("The orbits of J. Smith have two."), [""; 0]);
    assert_eq!(faults("The orbits of e.g. Newton have two."), [""; 0]);
    assert_eq!(faults("One \\ifshort two \\else Newton \\fi have two."), [""; 0]);
    assert_eq!(faults(&format!("The orbits of {}one, Newton have two.", "one ".repeat(20))), [""; 0]);
}

#[test]
fn a_word_that_macos_misreads_is_left_out() {
    assert_eq!(faults("The method we use for the mean of two theses."), [""; 0]);
    assert_eq!(faults("One can not only two."), [""; 0]);
    assert_eq!(faults("Next come panels a and b of a pre-trained model."), [""; 0]);
    assert_eq!(faults("One is a orbit."), ["a"]);
    assert_eq!(faults("One can not two."), ["can not"]);
}

fn server() -> Server<Vec<u8>> {
    Server::new(look as Look, |_| (), check as Check, Vec::new())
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
fn a_word_is_added_to_the_dictionary_from_the_menu() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static LEARNED: AtomicBool = AtomicBool::new(false);
    let look: Look = |word| if word.starts_with("convergance") && LEARNED.load(Relaxed) { None } else { look(word) };
    let mut server = Server::new(look, |word| LEARNED.store(word == "convergance", Relaxed), check as Check, Vec::new());
    open(&mut server, "a.tex", "convergance's tidse");
    server.publish();
    let message = &sent(&mut server)[0];
    assert_eq!(reported(message), ["convergance's", "tidse"]);
    let params = json!({ "textDocument": { "uri": "file:///none/a.tex" }, "context": { "diagnostics": [message["params"]["diagnostics"][0]] } });
    server.receive(&json!({ "jsonrpc": "2.0", "id": 1, "method": "textDocument/codeAction", "params": params }));
    let action = sent(&mut server)[0]["result"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(action["title"], "Add \"convergance\" to the dictionary");
    server.receive(&json!({ "jsonrpc": "2.0", "id": 2, "method": "workspace/executeCommand", "params": action["command"] }));
    assert_eq!(sent(&mut server)[0]["id"], 2);
    server.publish();
    assert_eq!(reported(&sent(&mut server)[0]), ["tidse"]);
}

fn read_all(server: &mut Server<Vec<u8>>) -> usize {
    std::iter::from_fn(|| server.read().then_some(())).count()
}

#[test]
fn errors_of_grammar_are_reported_beside_the_misspelled_words() {
    let mut server = server();
    open(&mut server, "a.tex", "One the\nthe convergance.\nTwo the \\emph{the} tidse.\nThree.");
    assert!(!server.publish());
    assert_eq!(reported(&sent(&mut server)[0]), ["convergance", "tidse"]);
    assert_eq!(read_all(&mut server), 3);
    assert!(!server.publish());
    let message = &sent(&mut server)[0];
    assert_eq!(reported(message), ["the the", "convergance", "tidse"]);
    let diagnostics = message["params"]["diagnostics"].as_array().unwrap();
    let range = json!({ "start": { "line": 0, "character": 4 }, "end": { "line": 1, "character": 3 } });
    assert_eq!((&diagnostics[0]["range"], &diagnostics[0]["source"]), (&range, &json!("grammar")));
    assert_eq!((&diagnostics[0]["data"]["corrections"], &diagnostics[1]["source"]), (&json!(["the"]), &json!("spelling")));
    assert_eq!((read_all(&mut server), server.publish(), sent(&mut server).len()), (0, false, 0));
}

#[test]
fn only_a_changed_sentence_is_read_again() {
    let mut server = server();
    open(&mut server, "a.tex", "One the the two. Three then four. Five.");
    server.publish();
    assert_eq!(read_all(&mut server), 3);
    server.publish();
    sent(&mut server);
    change(&mut server, 2, "One the the two. Three then fourth. Five.");
    assert!(server.publish());
    assert_eq!(reported(&sent(&mut server)[0]), ["the the"]);
    assert_eq!(read_all(&mut server), 0);
    server.settle();
    assert!(!server.publish());
    assert_eq!(read_all(&mut server), 1);
    server.publish();
    assert_eq!(reported(sent(&mut server).last().unwrap()), ["the the", "then"]);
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
