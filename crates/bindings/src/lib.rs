use pyo3::{
    exceptions::{PyImportError, PyMemoryError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyBytes, PyDict, PyMappingProxy, PyString, PyStringData, PyTuple},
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

struct Input<'a> {
    data: PyStringData<'a>,
    binary: bool,
}
impl Subject for Input<'_> {
    fn packed(&self) -> Option<(&[u8], usize)> {
        Some((self.data.as_bytes(), self.data.value_width_bytes()))
    }
    fn is_bytes(&self) -> bool {
        self.binary
    }
    fn unit_count(&self) -> usize {
        match self.data {
            PyStringData::Ucs1(s) => s.len(),
            PyStringData::Ucs2(s) => s.len(),
            PyStringData::Ucs4(s) => s.len(),
        }
    }
    fn unit(&self, i: usize) -> u32 {
        match self.data {
            PyStringData::Ucs1(s) => s[i] as u32,
            PyStringData::Ucs2(s) => s[i] as u32,
            PyStringData::Ucs4(s) => s[i],
        }
    }
}

#[pyclass(frozen, module = "recurs")]
struct Match {
    #[pyo3(get)]
    re: Py<PyAny>,
    #[pyo3(get)]
    string: Py<PyAny>,
    #[pyo3(get)]
    pos: usize,
    #[pyo3(get)]
    endpos: usize,
    record: recurs_core::MatchRecord,
    spans: pyo3::sync::PyOnceLock<Py<PyTuple>>,
}

#[pymethods]
impl Match {
    fn __traverse__(
        &self,
        visit: pyo3::class::PyVisit<'_>,
    ) -> Result<(), pyo3::class::PyTraverseError> {
        visit.call(&self.re)?;
        visit.call(&self.string)
    }

    #[getter]
    fn lastindex(&self) -> Option<u32> {
        self.record.lastindex
    }

    #[getter]
    fn regs<'py>(&self, py: Python<'py>) -> PyResult<Py<PyTuple>> {
        let spans = self.spans.get_or_try_init(py, || {
            PyTuple::new(py, (0..self.record.groups.len() + 1).map(|i| self._span(i)))
                .map(Bound::unbind)
        })?;
        Ok(spans.clone_ref(py))
    }
    fn _span(&self, i: usize) -> (isize, isize) {
        let span = if i == 0 {
            Some(&self.record.span)
        } else {
            self.record.groups.get(i - 1).and_then(Option::as_ref)
        };
        span.map_or((-1, -1), |s| (s.start as isize, s.end as isize))
    }
}

#[pyclass(frozen, module = "recurs", name = "Pattern", weakref)]
struct Compiled {
    program: Program,
    #[pyo3(get)]
    pattern: Py<PyAny>,
    names: pyo3::sync::PyOnceLock<Py<PyMappingProxy>>,
}

#[pymethods]
impl Compiled {
    fn __traverse__(
        &self,
        visit: pyo3::class::PyVisit<'_>,
    ) -> Result<(), pyo3::class::PyTraverseError> {
        visit.call(&self.pattern)
    }

    #[getter]
    fn flags(&self) -> i32 {
        self.program.flags() as i32
    }
    #[getter]
    fn groups(&self) -> u32 {
        self.program.groups()
    }
    #[getter]
    fn groupindex(&self, py: Python<'_>) -> PyResult<Py<PyMappingProxy>> {
        let value = self.names.get_or_try_init(py, || -> PyResult<_> {
            // Python exposes names in definition order. The core map sorts by name.
            let mut names: Vec<_> = self.program.group_names().iter().collect();
            names.sort_unstable_by_key(|(_, group)| **group);
            let index = PyDict::new(py);
            for (name, group) in names {
                index.set_item(name, group)?;
            }
            Ok(PyMappingProxy::new(py, index.as_mapping()).unbind())
        })?;
        Ok(value.clone_ref(py))
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn search<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get()
            .find(slf.as_any(), string, pos, endpos, MatchMode::Search)
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn r#match<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get()
            .find(slf.as_any(), string, pos, endpos, MatchMode::Prefix)
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn fullmatch<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get()
            .find(slf.as_any(), string, pos, endpos, MatchMode::Full)
    }
}

impl Compiled {
    fn find<'py>(
        &self,
        owner: &Bound<'py, PyAny>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
        mode: MatchMode,
    ) -> PyResult<Option<Match>> {
        let py = owner.py();
        let copy;
        let data = if string.is_instance_of::<PyString>() {
            if self.program.is_bytes() {
                return Err(PyTypeError::new_err(
                    "cannot use a bytes pattern on a string-like object",
                ));
            }
            string
        } else if self.program.is_bytes() && string.is_instance_of::<PyBytes>() {
            string
        } else {
            copy = owner.call_method1("_buffer", (string,))?;
            &copy
        };
        let binary = self.program.is_bytes();
        #[cfg(not(all(
            target_endian = "little",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )))]
        let points: Vec<u32>;
        let data = if binary {
            PyStringData::Ucs1(data.cast::<PyBytes>()?.as_bytes())
        } else {
            let text = data.cast::<PyString>()?;
            // SAFETY: PyO3 reads CPython's Unicode bitfields. Limit this to
            // the little-endian wheel architectures tested with all three
            // storage widths. The GIL and owner stay live through the scan.
            // Only offsets and strong Python references escape this call.
            #[cfg(all(
                target_endian = "little",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            unsafe {
                text.data()?
            }
            #[cfg(not(all(
                target_endian = "little",
                any(target_arch = "x86_64", target_arch = "aarch64")
            )))]
            {
                let encoded = py
                    .get_type::<PyString>()
                    .call_method1("encode", (text, "utf-32-le", "surrogatepass"))?;
                points = encoded
                    .cast::<PyBytes>()?
                    .as_bytes()
                    .chunks_exact(4)
                    .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
                    .collect();
                PyStringData::Ucs4(&points)
            }
        };
        let subject = Input { data, binary };
        let window = SearchWindow::new(subject.unit_count(), pos, endpos);
        let request = Request {
            subject: &subject,
            window,
            next: window.pos,
            mode,
            forbidden_empty: None,
        };
        let mut signals = Signals { py, pending: None };
        match self.program.find(request, &mut signals) {
            Ok(None) => Ok(None),
            Ok(Some(record)) => Ok(Some(Match {
                re: owner.clone().unbind(),
                string: string.clone().unbind(),
                pos: window.pos,
                endpos: window.endpos,
                record,
                spans: pyo3::sync::PyOnceLock::new(),
            })),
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
    source_obj: Py<PyAny>,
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
        Ok(program) => {
            return Ok((
                warnings,
                None,
                Some(Compiled {
                    program,
                    pattern: source_obj,
                    names: pyo3::sync::PyOnceLock::new(),
                }),
            ))
        }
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
    m.add_class::<Match>()?;
    m.add_class::<Compiled>()?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("unicode_version", profile(m.py())?.unicode)
}
