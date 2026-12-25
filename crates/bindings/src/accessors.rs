//! Positional FASTCALL descriptors for Match, plus groups(default=...).
//! The CPython descriptor validates self before entering each callback.
use super::{Match, Value};
use pyo3::{exceptions::PyTypeError, ffi, prelude::*, types::PyTuple};

// groups accepts one optional positional or keyword default. FASTCALL places
// keyword values after the positional arguments, in the order of kwnames.
unsafe extern "C" fn groups(
    object: *mut ffi::PyObject,
    args: *const *mut ffi::PyObject,
    nargs: isize,
    names: *mut ffi::PyObject,
) -> *mut ffi::PyObject {
    // SAFETY: the same method descriptor and lifetime rules as access apply.
    callback(object, |py, m| unsafe {
        let keywords = if names.is_null() {
            0
        } else {
            ffi::PyTuple_Size(names)
        };
        if nargs + keywords > 1
            || (keywords == 1
                && ffi::PyUnicode_CompareWithASCIIString(
                    ffi::PyTuple_GetItem(names, 0),
                    c"default".as_ptr(),
                ) != 0)
        {
            return Err(PyTypeError::new_err(
                "groups() accepts only one optional default",
            ));
        }
        let default = (nargs + keywords == 1).then(|| Borrowed::<PyAny>::from_ptr(py, *args));
        Ok(m.groups(py, default.as_deref())?.into_ptr())
    })
}

// PyDescr_NewMethod checks the receiver and CPython keeps self, arguments,
// and the attached interpreter alive through the call. No Python token or
// borrowed pointer escapes. The returned pointer owns a reference on success.
unsafe extern "C" fn access<const METHOD: u8>(
    object: *mut ffi::PyObject,
    args: *mut *mut ffi::PyObject,
    nargs: isize,
) -> *mut ffi::PyObject {
    callback(object, |py, m| unsafe {
        // FASTCALL permits a null args pointer only for an empty argument list.
        let key = |i: usize| Borrowed::from_ptr(py, *args.add(i));
        if METHOD == GROUP {
            let value = match nargs {
                0 => m.value(py, 0, None),
                1 => m.__getitem__(py, &key(0)),
                _ => PyTuple::new(
                    py,
                    (0..nargs as usize).map(|i| Value(m.__getitem__(py, &key(i)))),
                )
                .map(Bound::into_any),
            };
            return Ok(value?.into_ptr());
        }
        let i = match nargs {
            0 => 0,
            1 => m.index(key(0))?,
            _ => {
                let name = ["start", "end", "span"][METHOD as usize];
                return Err(PyTypeError::new_err(format!(
                    "{name} expected at most 1 argument, got {nargs}"
                )));
            }
        };
        let (a, b) = m.span_at(i);
        Ok(match METHOD {
            START => ffi::PyLong_FromSsize_t(a),
            END => ffi::PyLong_FromSsize_t(b),
            _ => {
                // PyTuple_Pack makes a fresh pair and takes its own references.
                let left = ffi::PyLong_FromSsize_t(a);
                if left.is_null() {
                    return Ok(left);
                }
                let right = ffi::PyLong_FromSsize_t(b);
                if right.is_null() {
                    ffi::Py_DECREF(left);
                    return Ok(right);
                }
                let pair = ffi::PyTuple_Pack(2, left, right);
                ffi::Py_DECREF(left);
                ffi::Py_DECREF(right);
                pair
            }
        })
    })
}

// SAFETY: only call from a Match descriptor with the interpreter attached.
// CPython keeps the receiver and arguments alive. Scope the token and
// borrows to this call, restore Python errors and contain Rust panics.
// A null result from a C constructor already has an exception set.
#[inline(always)]
unsafe fn callback(
    object: *mut ffi::PyObject,
    f: impl for<'py> FnOnce(Python<'py>, &Match) -> PyResult<*mut ffi::PyObject>
        + std::panic::UnwindSafe,
) -> *mut ffi::PyObject {
    match std::panic::catch_unwind(|| unsafe {
        let py = Python::assume_attached();
        let m = Borrowed::from_ptr(py, object)
            .cast_unchecked::<Match>()
            .get();
        match f(py, m) {
            Ok(ptr) => ptr,
            Err(error) => {
                error.restore(py);
                std::ptr::null_mut()
            }
        }
    }) {
        Ok(value) => value,
        Err(_) => unsafe {
            ffi::PyErr_SetString(ffi::PyExc_SystemError, c"Match accessor panicked".as_ptr());
            std::ptr::null_mut()
        },
    }
}

const START: u8 = 0;
const END: u8 = 1;
const SPAN: u8 = 2;
const GROUP: u8 = 3;

pub(super) fn register(py: Python<'_>) -> PyResult<()> {
    let cls = py.get_type::<Match>();
    macro_rules! register {
        ($id:ident, $name:literal, $signature:literal) => {
            register!(
                $name,
                $signature,
                PyCFunctionFast,
                access::<$id>,
                ffi::METH_FASTCALL
            )
        };
        ($name:literal, $signature:literal, $field:ident, $func:expr, $flags:expr) => {{
            // The definition must outlive every descriptor. The C API takes
            // a mutable pointer but only reads these static fields.
            static mut DEF: ffi::PyMethodDef = ffi::PyMethodDef {
                ml_name: concat!($name, "\0").as_ptr().cast(),
                ml_meth: ffi::PyMethodDefPointer { $field: $func },
                ml_flags: $flags,
                ml_doc: concat!($name, $signature, "\n--\n\n\0").as_ptr().cast(),
            };
            let method = unsafe {
                Bound::from_owned_ptr_or_err(
                    py,
                    ffi::PyDescr_NewMethod(cls.as_type_ptr(), std::ptr::addr_of_mut!(DEF)),
                )?
            };
            cls.setattr($name, method)?;
        }};
    }
    register!(START, "start", "($self, group=0, /)");
    register!(END, "end", "($self, group=0, /)");
    register!(SPAN, "span", "($self, group=0, /)");
    register!(
        "groups",
        "($self, /, default=None)",
        PyCFunctionFastWithKeywords,
        groups,
        ffi::METH_FASTCALL | ffi::METH_KEYWORDS
    );
    register!(GROUP, "group", "($self, *groups)");
    Ok(())
}
