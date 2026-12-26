mod cli;
mod fix;
mod gitdiff;
mod lexer;

pub use cli::{fix_state_path, read_last_fix, run_fix_cli, run_fix_io, LastFix};
pub use fix::{fix_all, fix_lines, FixResult};
pub use gitdiff::{changed_lines_since_head, diff_changed_lines, fix_buffer_for_file};

#[cfg(test)]
mod tests;
