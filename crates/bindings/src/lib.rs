use pyo3::{exceptions::PyImportError, prelude::*};
use recurs_core::Profile;

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let v = m.py().version_info();
    let profile = Profile::for_python(v.major, v.minor)
        .ok_or_else(|| PyImportError::new_err("recurs requires CPython 3.11–3.15"))?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("unicode_version", profile.unicode)
}
