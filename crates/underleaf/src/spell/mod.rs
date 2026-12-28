mod dictionary;
mod rules;
mod server;
#[cfg(test)]
mod tests;
mod words;

pub use server::serve;
