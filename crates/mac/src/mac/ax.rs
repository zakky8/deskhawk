//! The accessibility client API (`AXUIElement`) behind a small safe surface.
//!
//! Run on macOS in CI only, for what `see` and `invoke` ask of an app that
//! answers. Every call here sends one message to the app that owns the
//! element and waits for the answer at most the global messaging timeout,
//! which `MacSys::start` sets on the system-wide element. That is what keeps
//! a frozen app from blocking a read.

use std::ffi::c_void;
use std::ptr::NonNull;

use deskhawk_core::{Error, ErrorCode, Rect};
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXObserver, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFEqual, CFHash, CFNumber, CFRetained, CFString, CFType, CGPoint, CGSize,
};

use crate::permission::no_accessibility;

/// One accessibility element.
pub(crate) struct AxEl(CFRetained<AXUIElement>);

// SAFETY: an AXUIElementRef is an immutable Core Foundation object (a process
// id and an opaque token). Core Foundation retains and releases atomically,
// and every accessibility call on it is a self-contained message to the app.
unsafe impl Send for AxEl {}
// SAFETY: as above; nothing in the object changes after it is created, but
// for how long a call on it waits. `read::field_text` sets that while another
// thread may be asking the same element. It is one number, so that call is
// taken to wait for the one time or for the other, and nothing worse. This is
// assumed; it was not checked on a Mac.
unsafe impl Sync for AxEl {}

impl Clone for AxEl {
    fn clone(&self) -> Self {
        AxEl(self.0.clone())
    }
}

/// What one position of a bulk read holds.
pub(crate) enum Slot {
    Value(CFRetained<CFType>),
    /// The app reported this error for the attribute.
    Failed(AXError),
    /// Nothing there (the system's null object).
    Empty,
}

impl Slot {
    pub fn value(&self) -> Option<&CFType> {
        match self {
            Slot::Value(v) => Some(v),
            _ => None,
        }
    }

    /// The app was too late for it, so nobody knows whether there is one.
    pub fn is_late(&self) -> bool {
        matches!(self, Slot::Failed(e) if *e == AXError::CannotComplete)
    }

    /// The app said, in so many words, that the element has no such value.
    pub fn says_none(&self) -> bool {
        matches!(self, Slot::Failed(e) if *e == AXError::NoValue || *e == AXError::AttributeUnsupported)
    }

    /// What `read` takes from the value, or the empty one of its kind where
    /// there is none. `None` when nobody knows: the app answered with another
    /// error, or with a value of another kind.
    pub fn told<T: Default>(&self, read: impl Fn(&CFType) -> Option<T>) -> Option<T> {
        match self {
            Slot::Value(v) => read(v),
            Slot::Empty => Some(T::default()),
            Slot::Failed(_) => self.says_none().then(T::default),
        }
    }
}

pub(crate) fn cfstr(text: &str) -> CFRetained<CFString> {
    CFString::from_str(text)
}

/// An array of attribute names for a bulk read.
pub(crate) fn names(list: &[&str]) -> CFRetained<CFArray<CFString>> {
    let owned: Vec<CFRetained<CFString>> = list.iter().map(|n| cfstr(n)).collect();
    CFArray::from_retained_objects(&owned)
}

pub(crate) fn as_string(v: &CFType) -> Option<String> {
    v.downcast_ref::<CFString>().map(|s| s.to_string())
}

pub(crate) fn as_bool(v: &CFType) -> Option<bool> {
    if let Some(b) = v.downcast_ref::<CFBoolean>() {
        return Some(b.as_bool());
    }
    v.downcast_ref::<CFNumber>()
        .and_then(|n| n.as_i64())
        .map(|n| n != 0)
}

pub(crate) fn as_f64(v: &CFType) -> Option<f64> {
    if let Some(b) = v.downcast_ref::<CFBoolean>() {
        return Some(if b.as_bool() { 1.0 } else { 0.0 });
    }
    v.downcast_ref::<CFNumber>().and_then(|n| n.as_f64())
}

pub(crate) fn as_point(v: &CFType) -> Option<(f64, f64)> {
    let value = v.downcast_ref::<AXValue>()?;
    let mut p = CGPoint { x: 0.0, y: 0.0 };
    // SAFETY: `p` is a CGPoint, the type named in the call, and outlives it.
    let ok = unsafe { value.value(AXValueType::CGPoint, NonNull::from(&mut p).cast::<c_void>()) };
    ok.then_some((p.x, p.y))
}

pub(crate) fn as_size(v: &CFType) -> Option<(f64, f64)> {
    let value = v.downcast_ref::<AXValue>()?;
    let mut s = CGSize {
        width: 0.0,
        height: 0.0,
    };
    // SAFETY: `s` is a CGSize, the type named in the call, and outlives it.
    let ok = unsafe { value.value(AXValueType::CGSize, NonNull::from(&mut s).cast::<c_void>()) };
    ok.then_some((s.width, s.height))
}

/// The error an `AXValue` of the error kind carries.
fn as_ax_error(v: &CFType) -> Option<AXError> {
    let value = v.downcast_ref::<AXValue>()?;
    let mut code = AXError(0);
    // SAFETY: `code` is an AXError (a 32-bit integer), the type named in the call.
    let ok = unsafe {
        value.value(
            AXValueType::AXError,
            NonNull::from(&mut code).cast::<c_void>(),
        )
    };
    ok.then_some(code)
}

/// A rectangle in screen points from a position and a size.
pub(crate) fn rect_from(position: Option<(f64, f64)>, size: Option<(f64, f64)>) -> Rect {
    match (position, size) {
        (Some((x, y)), Some((w, h)))
            if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() =>
        {
            let clamp = |n: f64| n.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
            Rect::new(clamp(x), clamp(y), clamp(w).max(0), clamp(h).max(0))
        }
        _ => Rect::new(0, 0, 0, 0),
    }
}

/// Every member of an array that is an accessibility element.
pub(crate) fn elements(v: &CFType) -> Vec<AxEl> {
    let Some(array) = v.downcast_ref::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: a CFArray made by the system holds Core Foundation objects, and
    // each one is checked for its real type before use.
    let typed = unsafe { array.cast_unchecked::<CFType>() };
    typed
        .to_vec()
        .into_iter()
        .filter_map(|item| item.downcast::<AXUIElement>().ok())
        .map(AxEl)
        .collect()
}

/// The answers of a bulk read, or an error when the app was too late for one
/// of them: what is missing then is not known to be missing.
pub(crate) fn answered(slots: Vec<Slot>) -> Result<Vec<Slot>, AXError> {
    if slots.iter().any(Slot::is_late) {
        return Err(AXError::CannotComplete);
    }
    Ok(slots)
}

/// The error of the shared contract for an accessibility error.
pub(crate) fn error_for(e: AXError, doing: &str) -> Error {
    if e == AXError::CannotComplete {
        Error::timeout(format!("{doing}: the app did not answer"))
    } else if e == AXError::InvalidUIElement {
        Error::stale(format!("{doing}: the element is gone"))
    } else if e == AXError::APIDisabled {
        Error::new(ErrorCode::NoAccess, no_accessibility())
    } else if e == AXError::ActionUnsupported
        || e == AXError::AttributeUnsupported
        || e == AXError::NoValue
    {
        Error::refused(format!("{doing}: the element does not support it"))
    } else if e == AXError::NotImplemented {
        Error::refused(format!(
            "{doing}: the app does not support the accessibility API"
        ))
    } else {
        Error::os(format!("{doing}: accessibility error {}", e.0))
    }
}

impl AxEl {
    /// The top-level element of an app.
    pub fn app(pid: u32) -> AxEl {
        // SAFETY: the call takes any process id and returns a new object.
        AxEl(unsafe { AXUIElement::new_application(pid as i32) })
    }

    /// The system-wide element: the focused app and element, and the global timeout.
    pub fn system() -> AxEl {
        // SAFETY: the call has no arguments and returns a new object.
        AxEl(unsafe { AXUIElement::new_system_wide() })
    }

    /// The longest one call waits for an app. On the system-wide element
    /// this sets it for the whole process. On any other it is a part of this
    /// one object, and holds for every thread that asks the same object.
    pub fn set_timeout(&self, seconds: f32) -> bool {
        // SAFETY: a call on a live element with a plain number.
        unsafe { self.0.set_messaging_timeout(seconds) == AXError::Success }
    }

    /// One attribute.
    pub fn attr(&self, name: &str) -> Result<CFRetained<CFType>, AXError> {
        let mut out: *const CFType = std::ptr::null();
        // SAFETY: `out` is a valid place for one pointer and outlives the call.
        let err = unsafe {
            self.0
                .copy_attribute_value(&cfstr(name), NonNull::from(&mut out))
        };
        if err != AXError::Success {
            return Err(err);
        }
        match NonNull::new(out.cast_mut()) {
            // SAFETY: on success the call stored a reference the caller owns (the Copy rule).
            Some(p) => Ok(unsafe { CFRetained::from_raw(p) }),
            None => Err(AXError::NoValue),
        }
    }

    /// Several attributes in one message to the app, in the order asked.
    pub fn attrs(&self, wanted: &CFArray<CFString>) -> Result<Vec<Slot>, AXError> {
        let mut out: *const CFArray = std::ptr::null();
        // SAFETY: `wanted` holds strings, as the call needs, and `out` is a valid place for one pointer.
        let err = unsafe {
            self.0.copy_multiple_attribute_values(
                wanted.as_opaque(),
                AXCopyMultipleAttributeOptions(0),
                NonNull::from(&mut out),
            )
        };
        if err != AXError::Success {
            return Err(err);
        }
        let Some(p) = NonNull::new(out.cast_mut()) else {
            return Err(AXError::NoValue);
        };
        // SAFETY: on success the call stored a reference the caller owns (the Copy rule).
        let array: CFRetained<CFArray> = unsafe { CFRetained::from_raw(p) };
        // SAFETY: the members are Core Foundation objects: a value, an error
        // wrapped in an AXValue, or the null object. Each is type-checked before use.
        let typed = unsafe { array.cast_unchecked::<CFType>() };
        Ok(typed
            .to_vec()
            .into_iter()
            .map(|v| {
                if let Some(e) = as_ax_error(&v) {
                    Slot::Failed(e)
                } else if v.downcast_ref::<CFString>().is_some()
                    || v.downcast_ref::<CFNumber>().is_some()
                    || v.downcast_ref::<CFBoolean>().is_some()
                    || v.downcast_ref::<AXValue>().is_some()
                    || v.downcast_ref::<CFArray>().is_some()
                    || v.downcast_ref::<AXUIElement>().is_some()
                {
                    Slot::Value(v)
                } else {
                    Slot::Empty
                }
            })
            .collect())
    }

    /// The names of the actions the element offers.
    pub fn actions(&self) -> Result<Vec<String>, AXError> {
        let mut out: *const CFArray = std::ptr::null();
        // SAFETY: `out` is a valid place for one pointer and outlives the call.
        let err = unsafe { self.0.copy_action_names(NonNull::from(&mut out)) };
        if err != AXError::Success {
            return Err(err);
        }
        let Some(p) = NonNull::new(out.cast_mut()) else {
            return Ok(Vec::new());
        };
        // SAFETY: on success the call stored a reference the caller owns (the Copy rule).
        let array: CFRetained<CFArray> = unsafe { CFRetained::from_raw(p) };
        // SAFETY: the members are Core Foundation objects, type-checked before use.
        let typed = unsafe { array.cast_unchecked::<CFType>() };
        Ok(typed.to_vec().iter().filter_map(|v| as_string(v)).collect())
    }

    pub fn perform(&self, action: &str) -> AXError {
        // SAFETY: a call on a live element with a string; the app decides what it does.
        unsafe { self.0.perform_action(&cfstr(action)) }
    }

    pub fn set(&self, name: &str, value: &CFType) -> AXError {
        // SAFETY: a call on a live element with a string and a live value.
        unsafe { self.0.set_attribute_value(&cfstr(name), value) }
    }

    pub fn set_bool(&self, name: &str, value: bool) -> AXError {
        let flag: &CFType = CFBoolean::new(value);
        self.set(name, flag)
    }

    pub fn settable(&self, name: &str) -> bool {
        self.allows(name).unwrap_or(false)
    }

    /// The same, with an error when the app did not say.
    pub fn allows(&self, name: &str) -> Result<bool, AXError> {
        let mut yes: u8 = 0;
        // SAFETY: `yes` is a valid place for one Boolean and outlives the call.
        let err = unsafe {
            self.0
                .is_attribute_settable(&cfstr(name), NonNull::from(&mut yes))
        };
        if err != AXError::Success {
            return Err(err);
        }
        Ok(yes != 0)
    }

    /// The process the element belongs to.
    pub fn pid(&self) -> Option<u32> {
        let mut pid: i32 = 0;
        // SAFETY: `pid` is a valid place for one process id and outlives the call.
        let err = unsafe { self.0.pid(NonNull::from(&mut pid)) };
        (err == AXError::Success && pid > 0).then_some(pid as u32)
    }

    /// The system's hash of the element: equal for two references to the
    /// same element, which is what keeps a ref on its element across reads.
    pub fn hash(&self) -> u64 {
        let cf: &CFType = &self.0;
        CFHash(Some(cf)) as u64
    }

    /// Do the two references name the same element?
    pub fn same(&self, other: &AxEl) -> bool {
        let (a, b): (&CFType, &CFType) = (&self.0, &other.0);
        CFEqual(Some(a), Some(b))
    }

    /// The deepest element at a screen point. On the system-wide element
    /// this looks through every app, front to back.
    pub fn element_at(&self, x: f32, y: f32) -> Result<AxEl, AXError> {
        let mut out: *const AXUIElement = std::ptr::null();
        // SAFETY: `out` is a valid place for one pointer and outlives the call.
        let err = unsafe {
            self.0
                .copy_element_at_position(x, y, NonNull::from(&mut out))
        };
        if err != AXError::Success {
            return Err(err);
        }
        match NonNull::new(out.cast_mut()) {
            // SAFETY: on success the call stored a reference the caller owns (the Copy rule).
            Some(p) => Ok(AxEl(unsafe { CFRetained::from_raw(p) })),
            None => Err(AXError::NoValue),
        }
    }

    /// Ask an observer to report one kind of notification from this element
    /// and everything inside it.
    pub fn observe(
        &self,
        observer: &AXObserver,
        notification: &CFString,
        refcon: *mut c_void,
    ) -> AXError {
        // SAFETY: `refcon` is only handed back to the observer's callback, whose owner keeps it alive that long.
        unsafe { observer.add_notification(&self.0, notification, refcon) }
    }

    pub fn string(&self, name: &str) -> Option<String> {
        self.attr(name).ok().and_then(|v| as_string(&v))
    }

    pub fn boolean(&self, name: &str) -> Option<bool> {
        self.attr(name).ok().and_then(|v| as_bool(&v))
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.attr(name).ok().and_then(|v| as_f64(&v))
    }

    pub fn element(&self, name: &str) -> Result<AxEl, AXError> {
        self.attr(name)?
            .downcast::<AXUIElement>()
            .map(AxEl)
            .map_err(|_| AXError::NoValue)
    }

    pub fn children(&self, name: &str) -> Result<Vec<AxEl>, AXError> {
        self.attr(name).map(|v| elements(&v))
    }
}
