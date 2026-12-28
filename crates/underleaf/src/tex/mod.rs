mod accents;
mod check;
mod cli;
mod fix;
mod gitdiff;
pub(crate) mod lexer;
mod wordcount;

pub use check::{check_document, check_file, find_key_column, Finding, FindingKind, KeyKind};
pub use cli::{LastFix, read_last_fix, run_fix_cli};
pub use fix::{fix_all, fix_lines, FixResult};
pub use gitdiff::{changed_lines_since_head, fix_buffer_for_file};
pub(crate) use accents::decode;
pub(crate) use wordcount::{prose, with_accents};
pub use wordcount::{count_words, count_words_str, FileWordCount, WordCount};

#[cfg(test)]
mod tests;
