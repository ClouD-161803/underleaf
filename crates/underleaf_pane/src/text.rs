use underleaf::tex::WordCount;

pub const TAB: &str = "PDF";
pub const RECOMPILE: &str = "Recompile";
pub const FIT_TEXT: &str = "Fit text to width";
pub const FIT_PAGE: &str = "Fit page to window";
pub const BUILDING: &str = "Building the PDF.";
pub const NO_PDF: &str = "The build failed and did not produce a PDF. Press g l to open the log.";
pub const UNREADABLE: &str = "The build has ended, but its PDF could not be read.";
pub const FAULT: &str =
    "The build stopped after an internal error. Check Zed's log and try recompiling.";
pub const PAPER: &str = "Show full paper";
pub const DARK: &str = "Toggle dark mode";
pub const SWITCH: &str = "Switch figure colors";
pub const DRAFT: &str = "Draft mode without images";
pub const STOP: &str = "Stop at the first error";
pub const FOLLOW: &str = "Follow source cursor";
pub const WINDOW: &str = "In a window of its own";
pub const LOG: &str = "Open build log";
pub const WORDS: &str = "Count words";
pub const COPY: &str = "Save copy to Downloads";
pub const FIND: &str = "Find in the PDF";
pub const OPTIONS: &str = "Build options";
pub const NO_ROOT: &str = "A LaTeX root document was not found in this folder.";
pub const COPY_NO_PDF: &str = "A PDF has not been built yet. Recompile before saving a copy.";
pub const NO_LOG: &str = "A build log does not exist yet.";
pub const IN_PLACE: &str =
    "This paper could not be built in the cache folder and was built in place.";

pub fn fixes(count: usize) -> String {
    match count {
        1 => "1 fix".into(),
        count => format!("{count} fixes"),
    }
}

pub fn words(count: &WordCount) -> String {
    format!(
        "{} words: {} in the body, {} in headings, and {} in captions.",
        count.total(),
        count.body,
        count.headings,
        count.captions
    )
}

pub fn saved(name: &str) -> String {
    format!("Saved {name} to Downloads.")
}

pub fn copy_failed(error: &std::io::Error) -> String {
    format!("Could not save a copy to Downloads: {error}.")
}
