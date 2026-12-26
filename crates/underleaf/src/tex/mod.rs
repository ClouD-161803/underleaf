mod check;
mod cli;
mod fix;
mod gitdiff;
mod lexer;
mod wordcount;

pub use check::{check_document, check_file, find_key_column, Finding, FindingKind, KeyKind};
pub use cli::{fix_state_path, read_last_fix, run_fix_cli, run_fix_io, LastFix};
pub use fix::{fix_all, fix_lines, FixResult};
pub use gitdiff::{changed_lines_since_head, diff_changed_lines, fix_buffer_for_file};
pub use wordcount::{count_words, count_words_str, FileWordCount, WordCount};

#[cfg(test)]
mod tests;
