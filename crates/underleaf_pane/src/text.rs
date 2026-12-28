use underleaf::tex::WordCount;

pub const TAB: &str = "PDF";
pub const RECOMPILE: &str = "Recompile";
pub const FIT_TEXT: &str = "Fit: text width";
pub const FIT_PAGE: &str = "Fit: page width";
pub const BUILDING: &str = "Building the PDF.";
pub const NO_PDF: &str = "The build failed and did not produce a PDF. Press g l to open the log.";
pub const UNREADABLE: &str = "The build finished, but the PDF could not be read.";
pub const FAULT: &str =
    "The build stopped after an internal error. Run zed: open log and try recompiling.";
pub const PAPER: &str = "Show full paper";
pub const DARK: &str = "Dark PDF";
pub const SWITCH: &str = "Invert or restore figure colors";
pub const STOP: &str = "Stop at first error";
pub const FOLLOW: &str = "Always show both cursors";
pub const WINDOW: &str = "PDF in separate window";
pub const FIND: &str = "Find in the PDF";
pub const OPTIONS: &str = "Paper options";
pub const NO_ROOT: &str =
    "A LaTeX root document was not found. Open a paper folder or a .tex file.";
pub const NO_LOG: &str =
    "A build log is not available yet. Open a PDF or wait for the build to finish.";

pub fn failed_tooltip(errors: usize, log: Option<&str>) -> (String, String) {
    let title = match errors {
        0 => "Build failed".into(),
        1 => "Build failed (1 error)".into(),
        count => format!("Build failed ({count} errors)"),
    };
    let meta = match log {
        Some(name) => format!("Press g l in the PDF to open {name}"),
        None => "Press g l in the PDF to open the log".into(),
    };
    (title, meta)
}

pub fn fixes(count: usize) -> String {
    match count {
        1 => "1 fix on save".into(),
        count => format!("{count} fixes on save"),
    }
}

pub fn words(count: &WordCount) -> String {
    let unit = |count: usize| if count == 1 { "word" } else { "words" };
    if count.appendix > 0 {
        format!(
            "{} {} (body) + {} {} (appendix)",
            count.body,
            unit(count.body),
            count.appendix,
            unit(count.appendix),
        )
    } else {
        let total = count.total();
        format!("{total} {}", unit(total))
    }
}
