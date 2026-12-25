use pyo3::{
    exceptions::{PyImportError, PyMemoryError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyDict, PyTuple},
};
use recurs_core::{
    ErrorKind, InterruptCheck, MatchError, MatchMode, Profile, Program, Request, SearchWindow,
    Source, Subject,
};

struct Signals<'py> {
    py: Python<'py>,
    pending: Option<PyErr>,
}

impl InterruptCheck for Signals<'_> {
    fn interrupted(&mut self) -> bool {
        self.pending = self.py.check_signals().err();
        self.pending.is_some()
    }
}

// The Python wrapper supplies immutable bytes, ASCII or surrogate-preserving UTF-32.
struct Input<'a> {
    data: &'a [u8],
    binary: bool,
    wide: bool,
}
impl Subject for Input<'_> {
    fn is_bytes(&self) -> bool {
        self.binary
    }
    fn unit_count(&self) -> usize {
        if self.wide {
            self.data.len() / 4
        } else {
            self.data.len()
        }
    }
    fn unit(&self, i: usize) -> u32 {
        if self.wide {
            u32::from_le_bytes(self.data[4 * i..4 * i + 4].try_into().unwrap())
        } else {
            self.data[i].into()
        }
    }
}

type MatchData<'py> = (usize, usize, Bound<'py, PyTuple>, Option<u32>);

#[pyclass(frozen)]
struct Compiled(Program);

#[pymethods]
impl Compiled {
    #[getter]
    fn flags(&self) -> i32 {
        self.0.flags() as i32
    }
    #[getter]
    fn groups(&self) -> u32 {
        self.0.groups()
    }
    #[getter]
    fn groupindex<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        // Python exposes names in definition order. The core map sorts by name.
        let mut names: Vec<_> = self.0.group_names().iter().collect();
        names.sort_unstable_by_key(|(_, group)| **group);
        let index = PyDict::new(py);
        for (name, group) in names {
            index.set_item(name, group)?;
        }
        Ok(index)
    }

    fn find<'py>(
        &self,
        py: Python<'py>,
        data: &[u8],
        wide: bool,
        pos: isize,
        endpos: isize,
        mode: &str,
    ) -> PyResult<Option<MatchData<'py>>> {
        let subject = Input {
            data,
            binary: self.0.is_bytes(),
            wide,
        };
        let window = SearchWindow::new(subject.unit_count(), pos, endpos);
        let mode = match mode {
            "search" => MatchMode::Search,
            "match" => MatchMode::Prefix,
            "fullmatch" => MatchMode::Full,
            _ => return Err(PyValueError::new_err("unknown operation")),
        };
        let request = Request {
            subject: &subject,
            window,
            next: window.pos,
            mode,
            forbidden_empty: None,
        };
        let mut signals = Signals { py, pending: None };
        match self.0.find(request, &mut signals) {
            Ok(None) => Ok(None),
            Ok(Some(m)) => {
                // Python object sizes and offsets are bounded by Py_ssize_t.
                let spans = PyTuple::new(
                    py,
                    (0..m.groups.len() + 1).map(|i| {
                        let span = if i == 0 {
                            Some(&m.span)
                        } else {
                            m.groups[i - 1].as_ref()
                        };
                        span.map_or((-1, -1), |s| (s.start as isize, s.end as isize))
                    }),
                )?;
                Ok(Some((window.pos, window.endpos, spans, m.lastindex)))
            }
            Err(MatchError::Memory) => Err(PyMemoryError::new_err("cannot grow regex VM state")),
            Err(MatchError::Interrupted) => Err(signals.pending.expect("signal exception")),
            Err(MatchError::Unsupported) => Err(UnsupportedFeature::new_err(
                "pattern requires execution features beyond recurs 0.5",
            )),
            Err(MatchError::WrongKind) => Err(PyTypeError::new_err("subject type mismatch")),
            Err(MatchError::InvalidWindow) => Err(PyValueError::new_err("invalid window")),
        }
    }
}

pyo3::create_exception!(
    recurs,
    UnsupportedFeature,
    pyo3::exceptions::PyNotImplementedError
);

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
) -> PyResult<(Vec<Warning>, Option<Diagnostic>, Option<Compiled>)> {
    let mut points = Vec::new();
    let source = if binary {
        Source::Bytes(data)
    } else {
        if !data.len().is_multiple_of(4) {
            return Err(PyValueError::new_err("incomplete code point"));
        }
        points
            .try_reserve_exact(data.len() / 4)
            .map_err(|_| PyMemoryError::new_err("pattern too large"))?;
        points.extend(
            data.chunks_exact(4)
                .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap())),
        );
        Source::Text(&points)
    };
    let output = recurs_core::compile_with_digit_limit(profile(py)?, source, flags, digit_limit);
    let warnings = output
        .warnings
        .into_iter()
        .map(|w| (w.message, w.position, w.deprecated))
        .collect();
    let e = match output.result {
        Ok(program) => return Ok((warnings, None, Some(Compiled(program)))),
        Err(e) => e,
    };
    let kind = match e.kind {
        ErrorKind::Syntax => "syntax",
        ErrorKind::Overflow => "overflow",
        ErrorKind::DigitLimit | ErrorKind::Flags | ErrorKind::InvalidCodePoint => "value",
        ErrorKind::Recursion => "recursion",
        ErrorKind::Unsupported => "unsupported",
    };
    Ok((
        warnings,
        Some((kind, e.message, e.position, e.message_codepoints)),
        None,
    ))
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add(
        "UnsupportedFeature",
        m.py().get_type::<UnsupportedFeature>(),
    )?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("unicode_version", profile(m.py())?.unicode)
}
