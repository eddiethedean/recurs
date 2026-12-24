use pyo3::{
    exceptions::{PyImportError, PyValueError},
    prelude::*,
};
use recurs_core::{ErrorKind, Profile, Source};

fn profile(py: Python<'_>) -> PyResult<Profile> {
    let v = py.version_info();
    Profile::for_python(v.major, v.minor)
        .ok_or_else(|| PyImportError::new_err("recurs requires CPython 3.11–3.15"))
}

type Warning = (String, usize, bool);
type Diagnostic = (&'static str, String, Option<usize>, Option<Vec<u32>>);

#[pyfunction]
fn compile(
    py: Python<'_>,
    data: &[u8],
    binary: bool,
    flags: u32,
    digit_limit: usize,
) -> PyResult<(Vec<Warning>, Option<Diagnostic>)> {
    let points: Vec<u32>;
    let source = if binary {
        Source::Bytes(data)
    } else {
        if !data.len().is_multiple_of(4) {
            return Err(PyValueError::new_err("incomplete code point"));
        }
        points = data
            .chunks_exact(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        Source::Text(&points)
    };
    let output = recurs_core::compile_with_digit_limit(profile(py)?, source, flags, digit_limit);
    let warnings = output
        .warnings
        .into_iter()
        .map(|w| (w.message, w.position, w.deprecated))
        .collect();
    let error = output.result.err().map(|e| {
        let kind = match e.kind {
            ErrorKind::Syntax => "syntax",
            ErrorKind::Overflow => "overflow",
            ErrorKind::DigitLimit | ErrorKind::Flags | ErrorKind::InvalidCodePoint => "value",
            ErrorKind::Recursion => "recursion",
            ErrorKind::Unsupported => "unsupported",
        };
        (kind, e.message, e.position, e.message_codepoints)
    });
    Ok((warnings, error))
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("unicode_version", profile(m.py())?.unicode)
}
