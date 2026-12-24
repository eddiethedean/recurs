//! Compile Python regular expressions and execute literal patterns without an interpreter.
#![forbid(unsafe_code)]
mod analysis;
mod compiler;
mod parser;
mod profile;
mod vm;
mod window;

pub use analysis::{Bound, Width};
pub use compiler::Program;
pub use profile::Profile;
pub use vm::{InterruptCheck, MatchError, MatchMode, MatchRecord, Request, Subject};
pub use window::SearchWindow;

#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Text(&'a [u32]),
    Bytes(&'a [u8]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    Flags,
    Overflow,
    Recursion,
    Unsupported,
    InvalidCodePoint,
    DigitLimit,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CompileError {
    pub kind: ErrorKind,
    /// Rust-readable message with any lone surrogates escaped.
    pub message: String,
    /// Exact Python message when it cannot be represented by a Rust String.
    pub message_codepoints: Option<Vec<u32>>,
    pub position: Option<usize>,
}

impl CompileError {
    fn new(kind: ErrorKind, msg: impl Into<String>) -> Self {
        Self {
            kind,
            message: msg.into(),
            message_codepoints: None,
            position: None,
        }
    }
    fn syntax(pos: usize, msg: impl Into<String>) -> Self {
        Self {
            position: Some(pos),
            ..Self::new(ErrorKind::Syntax, msg)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Warning {
    pub message: String,
    pub position: usize,
    pub deprecated: bool,
}

#[derive(Debug)]
pub struct Compilation {
    pub warnings: Vec<Warning>,
    pub result: Result<Program, CompileError>,
}

/// Compile an owned program. Deliver warnings in order before handling the result.
pub fn compile(profile: Profile, source: Source<'_>, flags: u32) -> Compilation {
    compile_with_digit_limit(profile, source, flags, 4300)
}

/// Use the interpreter's decimal conversion limit. Zero disables the limit.
pub fn compile_with_digit_limit(
    profile: Profile,
    source: Source<'_>,
    flags: u32,
    digit_limit: usize,
) -> Compilation {
    let mut warnings = Vec::new();
    let result =
        parser::parse(profile, source, flags, digit_limit, &mut warnings).and_then(|mut tree| {
            let facts = analysis::analyze(&mut tree)?;
            Ok(compiler::emit(tree, facts))
        });
    Compilation { warnings, result }
}

#[cfg(test)]
mod tests;
