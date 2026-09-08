//! Optional AT-SPI access to focused editable text fields.
//!
//! A short-lived native child holds the SAME accessible object from read to
//! replace. Nothing is addressed by a guessed screen coordinate or child index
//! on apply. Native calls, traversal, strings, pipes and child lifetime are
//! bounded; libatspi is loaded only in the child and is an optional dependency.
//! Replacement edits only a range. Text-only accessibility can use Fcitx5 to
//! apply the edit while this helper verifies the same accessible field.

use super::desktop_input::{
    APPLY_TIMEOUT, PROBE_TIMEOUT, SESSION_TIMEOUT, read_frame, write_frame,
};
use hyprcorrect_core::input::{self, Snapshot};
use std::ffi::{CString, c_char, c_int, c_void};
use std::time::{Duration, Instant};

type Object = *mut c_void;
type Error = *mut *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    start: c_int,
    end: c_int,
}

#[derive(Clone, Copy)]
enum SelectionCheck {
    None,
    Exact(Selection),
    One,
}

/// All pointers live only in this helper process. Traversal retains at most
/// 4096 accessible references; the OS reclaims the AT-SPI cache on exit.
struct Api {
    _library: libloading::Library,
    init: unsafe extern "C" fn() -> c_int,
    timeout: unsafe extern "C" fn(c_int, c_int),
    desktop: unsafe extern "C" fn(c_int) -> Object,
    count: unsafe extern "C" fn(Object, Error) -> c_int,
    child: unsafe extern "C" fn(Object, c_int, Error) -> Object,
    pid: unsafe extern "C" fn(Object, Error) -> u32,
    state: unsafe extern "C" fn(Object) -> Object,
    contains: unsafe extern "C" fn(Object, c_int) -> c_int,
    role: unsafe extern "C" fn(Object, Error) -> c_int,
    text: unsafe extern "C" fn(Object) -> Object,
    editable: unsafe extern "C" fn(Object) -> Object,
    length: unsafe extern "C" fn(Object, Error) -> c_int,
    cursor: unsafe extern "C" fn(Object, Error) -> c_int,
    selections: unsafe extern "C" fn(Object, Error) -> c_int,
    selection: unsafe extern "C" fn(Object, c_int, Error) -> *mut Selection,
    add_selection: unsafe extern "C" fn(Object, c_int, c_int, Error) -> c_int,
    remove_selection: unsafe extern "C" fn(Object, c_int, Error) -> c_int,
    get: unsafe extern "C" fn(Object, c_int, c_int, Error) -> *mut c_char,
    delete: unsafe extern "C" fn(Object, c_int, c_int, Error) -> c_int,
    insert: unsafe extern "C" fn(Object, c_int, *const c_char, c_int, Error) -> c_int,
    set_cursor: unsafe extern "C" fn(Object, c_int, Error) -> c_int,
    free: unsafe extern "C" fn(Object),
    unref: unsafe extern "C" fn(Object),
    clear_cache: unsafe extern "C" fn(Object),
}

impl Api {
    fn load() -> Result<Self, String> {
        // Library names are fixed system sonames; no paths come from IPC.
        let library = unsafe { libloading::Library::new("libatspi.so.0") }
            .map_err(|_| "AT-SPI is not installed")?;
        macro_rules! symbol {
            ($name:literal) => {
                unsafe {
                    *library
                        .get(concat!($name, "\0").as_bytes())
                        .map_err(|_| "AT-SPI API unavailable")?
                }
            };
        }
        Ok(Self {
            init: symbol!("atspi_init"),
            timeout: symbol!("atspi_set_timeout"),
            desktop: symbol!("atspi_get_desktop"),
            count: symbol!("atspi_accessible_get_child_count"),
            child: symbol!("atspi_accessible_get_child_at_index"),
            pid: symbol!("atspi_accessible_get_process_id"),
            state: symbol!("atspi_accessible_get_state_set"),
            contains: symbol!("atspi_state_set_contains"),
            role: symbol!("atspi_accessible_get_role"),
            text: symbol!("atspi_accessible_get_text_iface"),
            editable: symbol!("atspi_accessible_get_editable_text_iface"),
            length: symbol!("atspi_text_get_character_count"),
            cursor: symbol!("atspi_text_get_caret_offset"),
            selections: symbol!("atspi_text_get_n_selections"),
            selection: symbol!("atspi_text_get_selection"),
            add_selection: symbol!("atspi_text_add_selection"),
            remove_selection: symbol!("atspi_text_remove_selection"),
            get: symbol!("atspi_text_get_text"),
            delete: symbol!("atspi_editable_text_delete_text"),
            insert: symbol!("atspi_editable_text_insert_text"),
            set_cursor: symbol!("atspi_text_set_caret_offset"),
            free: symbol!("g_free"),
            unref: symbol!("g_object_unref"),
            clear_cache: symbol!("atspi_accessible_clear_cache"),
            _library: library,
        })
    }

    fn state_has(&self, object: Object, required: &[c_int]) -> bool {
        unsafe {
            (self.clear_cache)(object);
            let state = (self.state)(object);
            if state.is_null() {
                return false;
            }
            let result = required
                .iter()
                .all(|flag| (self.contains)(state, *flag) != 0);
            (self.unref)(state);
            result
        }
    }

    fn snapshot(&self, object: Object) -> Result<Snapshot, String> {
        self.read_selected(object, SelectionCheck::None)
    }

    fn reported_selection(&self, text: Object) -> Option<Selection> {
        unsafe {
            let raw = (self.selection)(text, 0, std::ptr::null_mut());
            if raw.is_null() {
                return None;
            }
            let selection = *raw;
            (self.free)(raw.cast());
            (selection.start >= 0 && selection.end >= selection.start && selection.end <= 8192)
                .then_some(selection)
        }
    }

    fn has_selection(&self, text: Object, expected: SelectionCheck) -> bool {
        unsafe {
            if (self.selections)(text, std::ptr::null_mut())
                != i32::from(!matches!(expected, SelectionCheck::None))
            {
                return false;
            }
            let SelectionCheck::Exact(expected) = expected else {
                return true;
            };
            let raw = (self.selection)(text, 0, std::ptr::null_mut());
            if raw.is_null() {
                return false;
            }
            let result = *raw == expected;
            if !result && std::env::var_os("HYPRCORRECT_DEBUG_INPUT").is_some() {
                eprintln!(
                    "AT-SPI selection: expected {}..{}, received {}..{}",
                    expected.start,
                    expected.end,
                    (*raw).start,
                    (*raw).end
                );
            }
            (self.free)(raw.cast());
            result
        }
    }

    fn read_selected(&self, object: Object, selected: SelectionCheck) -> Result<Snapshot, String> {
        unsafe {
            // EDITABLE, ENABLED, FOCUSED, SENSITIVE. No terminal
            // or password role, and no selection that would change edit scope.
            if !self.state_has(object, &[7, 8, 12, 24])
                || matches!((self.role)(object, std::ptr::null_mut()), 40 | 60)
            {
                return Err("field does not expose plain editable text".into());
            }
            let text = (self.text)(object);
            if text.is_null() || !self.has_selection(text, selected) {
                return Err("field is unavailable or has a selection".into());
            }
            let count = (self.length)(text, std::ptr::null_mut());
            let cursor = (self.cursor)(text, std::ptr::null_mut());
            if !(0..=8192).contains(&count) || !(0..=count).contains(&cursor) {
                return Err("field exceeds limit or has no caret".into());
            }
            let raw = (self.get)(text, 0, count, std::ptr::null_mut());
            if raw.is_null() {
                return Err("could not read accessible text".into());
            }
            let len = libc::strnlen(raw, input::MAX_TEXT_BYTES + 1);
            let value = if len <= input::MAX_TEXT_BYTES {
                std::str::from_utf8(std::slice::from_raw_parts(raw.cast(), len))
                    .map(str::to_owned)
                    .ok()
            } else {
                None
            };
            (self.free)(raw.cast());
            let value = value.ok_or("invalid or oversized accessible text")?;
            if value
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
                || value.chars().count() != count as usize
                || (self.cursor)(text, std::ptr::null_mut()) != cursor
                || !self.has_selection(text, selected)
            {
                return Err("field changed during read".into());
            }
            let cursor =
                input::char_to_byte(&value, cursor as usize).ok_or("invalid accessible cursor")?;
            Snapshot::new(value, cursor)
        }
    }

    fn paste_range(
        &self,
        object: Object,
        pid: u32,
        original: &Snapshot,
        desired: &Snapshot,
    ) -> Result<(), String> {
        let (range, replacement) = original.edit_before_cursor(desired)?;
        if range.is_empty() {
            return Err("paste replacement requires a nonempty selection".into());
        }
        let focus = hyprcorrect_platform::linux::focus::query_active_window()
            .filter(|focus| focus.pid == pid)
            .ok_or("source window is no longer focused")?;
        let mut clipboard = super::paste::Clipboard::prepare(replacement)?;
        if self.snapshot(object)? != *original {
            return Err("field changed before selection".into());
        }
        let selected = Selection {
            start: original.text[..range.start].chars().count() as c_int,
            end: original.text[..range.end].chars().count() as c_int,
        };
        let text = unsafe { (self.text)(object) };
        if unsafe { (self.add_selection)(text, selected.start, selected.end, std::ptr::null_mut()) }
            == 0
        {
            return Err("application refused exact-range selection".into());
        }
        let verify = |check| -> Result<(), String> {
            let actual = self.read_selected(object, check)?;
            if actual.text != original.text || ![range.start, range.end].contains(&actual.cursor) {
                return Err("field changed before paste".into());
            }
            Ok(())
        };
        let mut verified = SelectionCheck::Exact(selected);
        let result = (|| {
            hyprcorrect_platform::linux::emit::wait_for_input_focus(&focus.address)
                .map_err(|e| e.to_string())?;
            if verify(verified).is_err() {
                // Some applications report shifted selection offsets around
                // emoji while selecting the requested characters correctly.
                // Verify actual copied bytes, never infer an offset correction.
                verify(SelectionCheck::One)?;
                // Pin even inconsistent reported offsets as opaque selection
                // identity, so a later changed selection cannot reuse readback.
                verified = SelectionCheck::Exact(
                    self.reported_selection(text)
                        .ok_or("selection offsets are unavailable")?,
                );
                verify(verified)?;
                hyprcorrect_platform::linux::emit::copy_selection(&focus.address)
                    .map_err(|e| e.to_string())?;
                clipboard.verify_selection(&original.text[range.clone()])?;
            }
            clipboard.verify()?;
            verify(verified)?;
            hyprcorrect_platform::linux::emit::paste_selection(&focus.address)
                .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + Duration::from_millis(1500);
            loop {
                if self.snapshot(object).is_ok_and(|s| s == *desired) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err("paste was not verified; inspect the field before retrying".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })();
        if result.is_err() && verify(verified).is_ok() {
            // Collapse only our own unchanged selection. Never send a blind
            // undo or modify another field after focus/text has changed.
            unsafe {
                (self.remove_selection)(text, 0, std::ptr::null_mut());
                (self.set_cursor)(text, selected.end, std::ptr::null_mut());
            }
        }
        let restored = clipboard.restore();
        result.and(restored)
    }

    fn find(&self, pid: u32) -> Option<(Object, Snapshot)> {
        let deadline = Instant::now() + Duration::from_millis(1200);
        unsafe {
            let root = (self.desktop)(0);
            if root.is_null() {
                return None;
            }
            let applications = (self.count)(root, std::ptr::null_mut());
            if !(0..=128).contains(&applications) {
                return None;
            }
            let mut retained = 1; // desktop root
            for index in 0..applications {
                if retained >= 4096 || Instant::now() >= deadline {
                    return None;
                }
                let app = (self.child)(root, index, std::ptr::null_mut());
                retained += usize::from(!app.is_null());
                if app.is_null() || (self.pid)(app, std::ptr::null_mut()) != pid {
                    continue;
                }
                let mut stack = vec![(app, 0)];
                while let Some((object, depth)) = stack.pop() {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    if self.state_has(object, &[12]) {
                        if (self.role)(object, std::ptr::null_mut()) == 60 {
                            return None;
                        }
                        // A known focused password, selection or non-editable
                        // control must not fall back to remembered keystrokes.
                        let snapshot = self.snapshot(object).unwrap_or_else(|_| {
                            Snapshot::new(String::new(), 0).expect("empty snapshot")
                        });
                        return Some((object, snapshot));
                    }
                    if depth >= 32 {
                        continue;
                    }
                    let children = (self.count)(object, std::ptr::null_mut());
                    if !(0..=2048).contains(&children) || retained + children as usize > 4096 {
                        return None;
                    }
                    for i in (0..children).rev() {
                        if Instant::now() >= deadline {
                            return None;
                        }
                        let child = (self.child)(object, i, std::ptr::null_mut());
                        if !child.is_null() {
                            retained += 1;
                            stack.push((child, depth + 1));
                        }
                    }
                }
            }
            None
        }
    }
}

/// Hidden child entry point. Its parent keeps the target object alive while
/// providers/review run, then sends the full desired plain-text state on stdin.
pub fn helper(pid: u32) -> Result<(), String> {
    super::desktop_input::limit_helper()?;
    let api = Api::load()?;
    unsafe {
        (api.timeout)(150, 150);
        if (api.init)() != 0 {
            return Err("AT-SPI bus is unavailable".into());
        }
    }
    let (object, original) = api.find(pid).ok_or("no supported accessible input")?;
    write_frame(&mut std::io::stdout(), &original, PROBE_TIMEOUT)?;
    let desired = read_frame(&mut std::io::stdin(), SESSION_TIMEOUT)?;
    // SINGLE_LINE is a property of the source field, not a promise from
    // the provider/review. Validate the desired state before any mutation.
    if desired.text.chars().count() > 8192
        || desired
            .text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        || (api.state_has(object, &[26]) && desired.text.chars().any(char::is_control))
    {
        return Err("replacement exceeds this field's limits".into());
    }
    let (range, replacement) = original.edit_before_cursor(&desired)?;
    if api.snapshot(object)? != original {
        return Err("text or caret changed; correction cancelled".into());
    }
    if desired == original {
        return write_frame(&mut std::io::stdout(), &original, APPLY_TIMEOUT);
    }
    // The accessible object provides field identity across review focus
    // changes. A fresh matching Fcitx transaction can now perform the edit.
    if let Some(result) = super::fcitx::apply_accessible(&original, &desired, || {
        if api.snapshot(object)? != original {
            return Err("field changed before input-method replacement".into());
        }
        Ok(())
    }) {
        result?;
        let actual = api.snapshot(object)?;
        return write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT);
    }
    let value = CString::new(replacement).map_err(|_| "invalid replacement")?;
    unsafe {
        let editable = (api.editable)(object);
        if editable.is_null() {
            api.paste_range(object, pid, &original, &desired)?;
            let actual = api.snapshot(object)?;
            return write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT);
        }
        let start = original.text[..range.start].chars().count() as c_int;
        let end = original.text[..range.end].chars().count() as c_int;
        if start != end && (api.delete)(editable, start, end, std::ptr::null_mut()) == 0 {
            return Err("application refused the range deletion".into());
        }
        let mut deleted = original.text.clone();
        deleted.replace_range(range.clone(), "");
        if api.snapshot(object)? != Snapshot::new(deleted, range.start)? {
            return Err("application did not confirm range deletion; inspect the field".into());
        }
        if !replacement.is_empty()
            && (api.insert)(
                editable,
                start,
                value.as_ptr(),
                replacement.len() as c_int,
                std::ptr::null_mut(),
            ) == 0
        {
            return Err("application refused insertion after deletion; inspect the field".into());
        }
        let text = (api.text)(object);
        let cursor = desired.text[..desired.cursor].chars().count() as c_int;
        if text.is_null() || (api.set_cursor)(text, cursor, std::ptr::null_mut()) == 0 {
            return Err("text changed, but the application refused the cursor position".into());
        }
    }
    let actual = api.snapshot(object)?;
    write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT)
}
