use objc2::rc::autoreleasepool;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{NSRange, NSString};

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
