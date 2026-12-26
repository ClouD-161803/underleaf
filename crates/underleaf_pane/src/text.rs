pub const TAB: &str = "PDF";
pub const RECOMPILE: &str = "Recompile";
pub const FIT_TEXT: &str = "Fit text to width";
pub const FIT_PAGE: &str = "Fit page to window";
pub const BUILDING: &str = "The first build is running.";
pub const NO_PDF: &str = "There is no PDF yet. The build failed.";
pub const FAULT: &str = "The build stopped on an internal error.";
pub const PAPER: &str = "Show the paper";
pub const DARK: &str = "Switch dark mode";
pub const DRAFT: &str = "Draft without images";
pub const STOP: &str = "Stop at the first error";
pub const FOLLOW: &str = "Follow the cursor";
pub const WINDOW: &str = "In a window of its own";
pub const LOG: &str = "Open the log";
pub const COPY: &str = "Save a copy to Downloads";

pub fn saved(name: &str) -> String {
    format!("{name} is in Downloads.")
}
