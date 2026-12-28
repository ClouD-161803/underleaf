use super::grammar::Fault;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{NSArray, NSDictionary, NSRange, NSString, NSTextCheckingType, NSValue};
use std::ops::Range;

/// The corrections of a word that is in neither the American nor the British dictionary of macOS.
pub fn look(word: &str) -> Option<Vec<String>> {
    autoreleasepool(|_| {
        let checker = NSSpellChecker::sharedSpellChecker();
        let text = NSString::from_str(word);
        let known = |language: &str| {
            let language = NSString::from_str(language);
            let none = std::ptr::null_mut();
            let wrong = unsafe {
                checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                    &text,
                    0,
                    Some(&language),
                    false,
                    0,
                    none,
                )
            };
            wrong.length == 0
        };
        if known("en") || known("en_GB") {
            return None;
        }
        let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(
            NSRange::new(0, text.length()),
            &text,
            Some(&NSString::from_str("en")),
            0,
        );
        Some(guesses.map_or(Vec::new(), |guesses| guesses.iter().map(|guess| guess.to_string()).collect()))
    })
}

/// Adds a word to the dictionary that all the apps of this Mac share.
pub fn learn(word: &str) {
    autoreleasepool(|_| NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word)));
}

/// The errors that macOS finds in the grammar of a sentence.
pub fn proofread(sentence: &str) -> Vec<Fault> {
    autoreleasepool(|_| {
        let text = NSString::from_str(sentence);
        // Without the type of the spelling, errors of grammar are not found.
        let types = NSTextCheckingType::Spelling | NSTextCheckingType::Grammar;
        let results = unsafe {
            NSSpellChecker::sharedSpellChecker()
                .checkString_range_types_options_inSpellDocumentWithTag_orthography_wordCount(
                    &text,
                    NSRange::new(0, text.length()),
                    types.0,
                    None,
                    0,
                    None,
                    std::ptr::null_mut(),
                )
        };
        let results = results.iter().filter(|result| result.resultType() == NSTextCheckingType::Grammar);
        let details = results.flat_map(|result| {
            let start = result.range().location;
            result.grammarDetails().into_iter().flatten().map(move |detail| (start, detail))
        });
        details.filter_map(|(start, detail)| fault(sentence, start, &detail)).collect()
    })
}

fn fault(sentence: &str, start: usize, detail: &NSDictionary<NSString, AnyObject>) -> Option<Fault> {
    let value = |key: &str| detail.objectForKey(&NSString::from_str(key));
    let string = |value: Retained<AnyObject>| value.downcast::<NSString>().ok().map(|string| string.to_string());
    let range = unsafe { value("NSGrammarRange")?.downcast::<NSValue>().ok()?.rangeValue() };
    let start = start + range.location;
    let corrections = value("NSGrammarCorrections").and_then(|value| value.downcast::<NSArray>().ok());
    Some(Fault {
        part: bytes(sentence, start..start + range.length),
        message: string(value("NSGrammarUserDescription")?)?.replace("  ", " "),
        corrections: corrections.map_or(Vec::new(), |corrections| corrections.iter().filter_map(string).collect()),
    })
}

/// The bytes of a range of UTF-16 units.
fn bytes(text: &str, units: Range<usize>) -> Range<usize> {
    let mut seen = 0;
    let starts = text.char_indices().map(|(at, c)| {
        seen += c.len_utf16();
        (at, seen - c.len_utf16())
    });
    let starts: Vec<_> = starts.collect();
    let byte = |unit| starts.iter().find(|(_, seen)| *seen >= unit).map_or(text.len(), |(at, _)| *at);
    byte(units.start)..byte(units.end)
}
