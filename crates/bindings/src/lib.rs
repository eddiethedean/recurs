mod accessors;

use pyo3::{
    exceptions::{PyImportError, PyIndexError, PyMemoryError, PyTypeError, PyValueError},
    ffi,
    prelude::*,
    types::{PyByteArray, PyBytes, PyDict, PyMappingProxy, PyString, PyStringData, PyTuple},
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
    re: Py<Compiled>,
    #[pyo3(get)]
    string: Py<PyAny>,
    #[pyo3(get)]
    pos: usize,
    #[pyo3(get)]
    endpos: usize,
    record: recurs_core::MatchRecord,
    spans: pyo3::sync::PyOnceLock<Py<PyTuple>>,
}

impl Drop for Match {
    fn drop(&mut self) {
        if !self.record.groups.is_empty() {
            self.record.recycle_groups();
        }
    }
}

// Let PyTuple::new consume a fallible iterator without an intermediate Vec.
struct Value<'py>(PyResult<Bound<'py, PyAny>>);
impl<'py> IntoPyObject<'py> for Value<'py> {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;
    fn into_pyobject(self, _: Python<'py>) -> PyResult<Self::Output> {
        self.0
    }
}

// Re-fetch mutable subjects on each access and release the export using
// the caller's attachment. Dropping PyBuffer would attach a second time.
fn with_array<T>(
    s: &Bound<'_, PyAny>,
    read: impl FnOnce(&[pyo3::buffer::ReadOnlyCell<u8>]) -> PyResult<T>,
) -> PyResult<T> {
    let py = s.py();
    let buffer = pyo3::buffer::PyUntypedBuffer::get(s)?;
    let result = buffer
        .as_typed::<u8>()?
        .as_slice(py)
        .ok_or_else(|| PyTypeError::new_err("expected contiguous buffer"))
        .and_then(read);
    buffer.release(py);
    result
}

fn copy_range<'py>(
    py: Python<'py>,
    bytes: &[pyo3::buffer::ReadOnlyCell<u8>],
    start: usize,
    end: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let slice = &bytes[start.min(bytes.len())..end.min(bytes.len())];
    Ok(PyBytes::new_with(py, slice.len(), |out| {
        for (dst, src) in out.iter_mut().zip(slice) {
            *dst = src.get();
        }
        Ok(())
    })?
    .into_any())
}

impl Match {
    #[inline(always)]
    fn index(&self, key: Borrowed<'_, '_, PyAny>) -> PyResult<usize> {
        let py = key.py();
        // SAFETY: the key is live with the GIL. NULL asks CPython to clip
        // oversized integers, which are out of range for any capture.
        if unsafe { ffi::PyIndex_Check(key.as_ptr()) } != 0 {
            let i = unsafe { ffi::PyNumber_AsSsize_t(key.as_ptr(), std::ptr::null_mut()) };
            if i == -1 {
                if let Some(e) = PyErr::take(py) {
                    return Err(e);
                }
            }
            if (i as usize) <= self.record.groups.len() {
                return Ok(i as usize);
            }
        } else if !self.re.get().program.group_names().is_empty() {
            let names = self.re.get().index(py)?;
            return pyo3::sync::critical_section::with_critical_section(
                names.dict.bind(py),
                || {
                    // SAFETY: names.dict is owned by the pattern. With the GIL held,
                    // consume the borrowed integer before executing any more Python.
                    let index =
                        unsafe { ffi::PyDict_GetItemWithError(names.dict.as_ptr(), key.as_ptr()) };
                    if index.is_null() {
                        if let Some(error) = PyErr::take(py) {
                            return Err(error);
                        }
                    } else if unsafe { ffi::PyLong_CheckExact(index) } != 0 {
                        let i = unsafe { ffi::PyLong_AsSsize_t(index) };
                        if i == -1 {
                            if let Some(error) = PyErr::take(py) {
                                return Err(error);
                            }
                        }
                        if (i as usize) <= self.record.groups.len() {
                            return Ok(i as usize);
                        }
                    }
                    Err(PyIndexError::new_err("no such group"))
                },
            );
        }
        Err(PyIndexError::new_err("no such group"))
    }

    fn groups<'py>(
        &self,
        py: Python<'py>,
        default: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyTuple>> {
        let text = self.string.bind(py);
        if text.is_instance_of::<PyString>() {
            // SAFETY: the checked Unicode string is live throughout extraction.
            // Match offsets are code points and the C API returns an owned reference.
            return PyTuple::new(
                py,
                self.record.groups.iter().map(|span| {
                    Value(match span {
                        Some(s) => unsafe {
                            Bound::from_owned_ptr_or_err(
                                py,
                                ffi::PyUnicode_Substring(
                                    text.as_ptr(),
                                    s.start as isize,
                                    s.end as isize,
                                ),
                            )
                        },
                        None => Ok(default.cloned().unwrap_or_else(|| py.None().into_bound(py))),
                    })
                }),
            );
        }
        if text.is_exact_instance_of::<PyByteArray>() {
            return with_array(text, |bytes| {
                PyTuple::new(
                    py,
                    self.record.groups.iter().map(|span| {
                        Value(match span {
                            Some(s) => copy_range(py, bytes, s.start, s.end),
                            None => {
                                Ok(default.cloned().unwrap_or_else(|| py.None().into_bound(py)))
                            }
                        })
                    }),
                )
            });
        }
        PyTuple::new(
            py,
            (0..self.record.groups.len()).map(|i| Value(self.value(py, i + 1, default))),
        )
    }

    fn span_at(&self, i: usize) -> (isize, isize) {
        let span = if i == 0 {
            Some(&self.record.span)
        } else {
            self.record.groups[i - 1].as_ref()
        };
        span.map_or((-1, -1), |s| (s.start as isize, s.end as isize))
    }

    #[inline(always)]
    fn value<'py>(
        &self,
        py: Python<'py>,
        i: usize,
        default: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let (a, b) = self.span_at(i);
        if a < 0 {
            return Ok(default.cloned().unwrap_or_else(|| py.None().into_bound(py)));
        }
        let s = self.string.bind(py);
        if s.is_instance_of::<PyString>() {
            // SAFETY: the bound object's type is checked. The substring API
            // returns a new reference or an exception and accepts code point offsets.
            return unsafe {
                Bound::from_owned_ptr_or_err(py, ffi::PyUnicode_Substring(s.as_ptr(), a, b))
            };
        }
        if let Ok(text) = s.cast::<PyBytes>() {
            let bytes = text.as_bytes();
            if a == 0 && b as usize == bytes.len() && s.is_exact_instance_of::<PyBytes>() {
                return Ok(s.clone());
            }
            return Ok(PyBytes::new(py, &bytes[a as usize..b as usize]).into_any());
        }
        if s.is_exact_instance_of::<PyByteArray>() {
            return with_array(s, |bytes| copy_range(py, bytes, a as usize, b as usize));
        }
        self.re.bind(py).call_method1("_slice_buffer", (s, a, b))
    }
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
            PyTuple::new(
                py,
                (0..self.record.groups.len() + 1).map(|i| self.span_at(i)),
            )
            .map(Bound::unbind)
        })?;
        Ok(spans.clone_ref(py))
    }

    fn __getitem__<'py>(
        &self,
        py: Python<'py>,
        key: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        // Prefer exact integer keys for subscripting. Other indices and
        // names keep the shared resolver, including __index__ callbacks.
        // SAFETY: the GIL and key are held for this call.
        if unsafe { ffi::PyLong_CheckExact(key.as_ptr()) } != 0 {
            let i = unsafe { ffi::PyLong_AsSsize_t(key.as_ptr()) };
            if i == -1 {
                if let Some(e) = PyErr::take(py) {
                    if !e.is_instance_of::<pyo3::exceptions::PyOverflowError>(py) {
                        return Err(e);
                    }
                }
            }
            if (i as usize) <= self.record.groups.len() {
                return self.value(py, i as usize, None);
            }
            return Err(PyIndexError::new_err("no such group"));
        }
        self.value(py, self.index(key.as_borrowed())?, None)
    }
    #[pyo3(signature=(default=None))]
    fn groupdict<'py>(
        &self,
        py: Python<'py>,
        default: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (i, name) in &self.re.get().index(py)?.ordered {
            dict.set_item(name.bind(py), self.value(py, *i, default)?)?;
        }
        Ok(dict)
    }
    #[getter]
    fn lastgroup(&self, py: Python<'_>) -> PyResult<Option<Py<PyString>>> {
        let Some(i) = self.record.lastindex else {
            return Ok(None);
        };
        if self.re.get().program.group_names().is_empty() {
            return Ok(None);
        }
        let entries = &self.re.get().index(py)?.ordered;
        // If every capture is named, definition order is a dense index.
        if entries.len() == self.record.groups.len() {
            return Ok(Some(entries[i as usize - 1].1.clone_ref(py)));
        }
        Ok(entries
            .binary_search_by_key(&(i as usize), |v| v.0)
            .ok()
            .map(|k| entries[k].1.clone_ref(py)))
    }
}

struct Names {
    dict: Py<PyDict>,
    proxy: Py<PyMappingProxy>,
    ordered: Vec<(usize, Py<PyString>)>,
}

impl Compiled {
    fn index(&self, py: Python<'_>) -> PyResult<&Names> {
        self.names.get_or_try_init(py, || {
            let mut ordered: Vec<_> = self
                .program
                .group_names()
                .iter()
                .map(|(name, i)| (*i as usize, PyString::new(py, name).unbind()))
                .collect();
            ordered.sort_unstable_by_key(|e| e.0);
            let index = PyDict::new(py);
            for (i, name) in &ordered {
                index.set_item(name.bind(py), i)?;
            }
            Ok(Names {
                proxy: PyMappingProxy::new(py, index.as_mapping()).unbind(),
                dict: index.unbind(),
                ordered,
            })
        })
    }
}

#[pyclass(frozen, module = "recurs", name = "Pattern", weakref)]
struct Compiled {
    program: Program,
    #[pyo3(get)]
    pattern: Py<PyAny>,
    names: pyo3::sync::PyOnceLock<Names>,
    hash: std::sync::OnceLock<isize>,
}

#[pymethods]
impl Compiled {
    fn __traverse__(
        &self,
        visit: pyo3::class::PyVisit<'_>,
    ) -> Result<(), pyo3::class::PyTraverseError> {
        visit.call(&self.pattern)
    }

    fn __eq__<'py>(
        &self,
        py: Python<'py>,
        other: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let Ok(other) = other.cast::<Compiled>() else {
            return Ok(py.NotImplemented().into_bound(py));
        };
        let other = other.get();
        if self.flags() != other.flags() {
            return Ok(pyo3::types::PyBool::new(py, false).to_owned().into_any());
        }
        self.pattern
            .bind(py)
            .rich_compare(other.pattern.bind(py), pyo3::basic::CompareOp::Eq)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<isize> {
        if let Some(value) = self.hash.get() {
            return Ok(*value);
        }
        let pattern = self.pattern.bind(py);
        let value = (pattern, self.flags()).into_pyobject(py)?.hash()?;
        if pattern.is_exact_instance_of::<PyString>() || pattern.is_exact_instance_of::<PyBytes>() {
            let _ = self.hash.set(value);
        }
        Ok(value)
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
        Ok(self.index(py)?.proxy.clone_ref(py))
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn search<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get().find(slf, string, pos, endpos, MatchMode::Search)
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn r#match<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get().find(slf, string, pos, endpos, MatchMode::Prefix)
    }
    #[pyo3(signature=(string,pos=0,endpos=isize::MAX))]
    fn fullmatch<'py>(
        slf: &Bound<'py, Self>,
        string: &Bound<'py, PyAny>,
        pos: isize,
        endpos: isize,
    ) -> PyResult<Option<Match>> {
        slf.get().find(slf, string, pos, endpos, MatchMode::Full)
    }
}

impl Compiled {
    fn find<'py>(
        &self,
        owner: &Bound<'py, Self>,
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
            copy = if self.program.is_bytes() && string.is_exact_instance_of::<PyByteArray>() {
                // SAFETY: CPython takes a snapshot of this exact bytearray.
                // No borrowed pointer into mutable storage crosses a signal check.
                unsafe {
                    Bound::from_owned_ptr_or_err(py, ffi::PyBytes_FromObject(string.as_ptr()))?
                }
            } else {
                owner.call_method1("_buffer", (string,))?
            };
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
                    hash: std::sync::OnceLock::new(),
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
    accessors::register(m.py())?;
    m.add_class::<Compiled>()?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("unicode_version", profile(m.py())?.unicode)
}
