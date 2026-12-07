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

// Web composers can sit below dozens of layout/accessibility containers (X's
// editor is over 40 levels deep). Traversal is iterative, so this does not grow
// the call stack; the existing time and 4096-object limits still bound work.
const MAX_TREE_DEPTH: usize = 128;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextOffsets {
    Characters,
    Utf16,
}

#[derive(Clone, Copy)]
enum Toolkit {
    Standard,
    Qt,
    Gecko,
}

#[derive(Clone, Copy)]
struct TextTarget {
    object: Object,
    focus_root: Object,
    window: Object,
    toolkit: Toolkit,
}

struct Field {
    target: TextTarget,
    snapshot: Snapshot,
    offsets: TextOffsets,
    prefer_paste: bool,
}

struct AccessibleRef {
    object: Object,
    release: Option<unsafe extern "C" fn(Object)>,
}

fn is_masked_text(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    // GTK 4 exposes display text even when a masked entry omits the password
    // input purpose (and therefore PASSWORD_TEXT). Common all-mask values are
    // not a usable correction source. Explicit password roles are refused
    // before reading; this also stops a provider from replacing mask glyphs.
    matches!(first, '*' | '\u{2022}' | '\u{25cf}') && chars.all(|c| c == first)
}

impl AccessibleRef {
    fn into_raw(self) -> Object {
        let object = self.object;
        std::mem::forget(self);
        object
    }
}

impl Drop for AccessibleRef {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            unsafe { release(self.object) };
        }
    }
}

struct AccessibilityClient<'a> {
    api: &'a Api,
    listener: Object,
}

impl Drop for AccessibilityClient<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.deregister)(
                self.listener,
                c"object:state-changed:focused".as_ptr(),
                std::ptr::null_mut(),
            );
            (self.api.unref)(self.listener);
        }
    }
}

unsafe extern "C" fn discard_focus_event(event: Object, data: Object) {
    // AT-SPI transfers the event to the callback. Nothing is inspected or
    // retained: this subscription only activates lazy accessibility bridges.
    let api = unsafe { &*data.cast::<Api>() };
    unsafe { (api.boxed_free)((api.event_type)(), event) };
}

fn decode_text(
    value: String,
    count: usize,
    toolkit: Toolkit,
) -> Result<(String, TextOffsets), String> {
    // Gecko's DOM-to-ATK conversion pads every non-BMP character with one
    // U+FEFF so codepoint indices equal DOM UTF-16 offsets. These markers are
    // not document text. Remove exactly that padding, preserving real BOMs,
    // and require the normalized UTF-16 length to match the reported count.
    if matches!(toolkit, Toolkit::Gecko) && value.chars().any(|c| c.len_utf16() == 2) {
        let mut normalized = String::with_capacity(value.len());
        let mut chars = value.chars();
        while let Some(character) = chars.next() {
            normalized.push(character);
            if character.len_utf16() == 2 && chars.next() != Some('\u{feff}') {
                return Err("unrecognized accessible Unicode padding".into());
            }
        }
        if normalized.encode_utf16().count() != count {
            return Err("accessible Unicode padding does not match its offsets".into());
        }
        return Ok((normalized, TextOffsets::Utf16));
    }
    let offsets = TextOffsets::from_count(&value, count)
        .ok_or("accessible text length does not match its offsets")?;
    Ok((value, offsets))
}

impl TextOffsets {
    // AT-SPI specifies character offsets, but some editors (including Writer)
    // report UTF-16 units. Accept only an encoding proven by the full text and
    // reported count; never guess a shift around an individual glyph.
    fn from_count(text: &str, count: usize) -> Option<Self> {
        if text.chars().count() == count {
            Some(Self::Characters)
        } else if text.encode_utf16().count() == count {
            Some(Self::Utf16)
        } else {
            None
        }
    }

    fn to_byte(self, text: &str, offset: usize) -> Option<usize> {
        let mut units = 0;
        for (byte, character) in text.char_indices() {
            if units == offset {
                return Some(byte);
            }
            units += match self {
                Self::Characters => 1,
                Self::Utf16 => character.len_utf16(),
            };
        }
        (units == offset).then_some(text.len())
    }

    fn byte_to_offset(self, text: &str, byte: usize) -> Option<c_int> {
        let prefix = text.get(..byte)?;
        c_int::try_from(match self {
            Self::Characters => prefix.chars().count(),
            Self::Utf16 => prefix.encode_utf16().count(),
        })
        .ok()
    }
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
    toolkit: unsafe extern "C" fn(Object, Error) -> *mut c_char,
    text: unsafe extern "C" fn(Object) -> Object,
    character: unsafe extern "C" fn(Object, c_int, Error) -> u32,
    hypertext: unsafe extern "C" fn(Object) -> Object,
    link_index: unsafe extern "C" fn(Object, c_int, Error) -> c_int,
    link: unsafe extern "C" fn(Object, c_int, Error) -> Object,
    link_object: unsafe extern "C" fn(Object, c_int, Error) -> Object,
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
    listener: unsafe extern "C" fn(
        unsafe extern "C" fn(Object, Object),
        Object,
        Option<unsafe extern "C" fn(Object)>,
    ) -> Object,
    register: unsafe extern "C" fn(Object, *const c_char, Error) -> c_int,
    deregister: unsafe extern "C" fn(Object, *const c_char, Error) -> c_int,
    event_type: unsafe extern "C" fn() -> usize,
    boxed_free: unsafe extern "C" fn(usize, Object),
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
            toolkit: symbol!("atspi_accessible_get_toolkit_name"),
            text: symbol!("atspi_accessible_get_text_iface"),
            character: symbol!("atspi_text_get_character_at_offset"),
            hypertext: symbol!("atspi_accessible_get_hypertext_iface"),
            link_index: symbol!("atspi_hypertext_get_link_index"),
            link: symbol!("atspi_hypertext_get_link"),
            link_object: symbol!("atspi_hyperlink_get_object"),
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
            listener: symbol!("atspi_event_listener_new"),
            register: symbol!("atspi_event_listener_register"),
            deregister: symbol!("atspi_event_listener_deregister"),
            event_type: symbol!("atspi_event_get_type"),
            boxed_free: symbol!("g_boxed_free"),
            _library: library,
        })
    }

    fn activate(&self) -> Result<AccessibilityClient<'_>, String> {
        // ATK-based apps may not publish their tree until a client subscribes.
        // Do this only for this on-demand transaction; no keyboard or text
        // events are requested, and no event history is used for corrections.
        unsafe {
            let listener = (self.listener)(
                discard_focus_event,
                (self as *const Self).cast_mut().cast(),
                None,
            );
            if listener.is_null() {
                return Err("could not activate accessibility client".into());
            }
            let client = AccessibilityClient {
                api: self,
                listener,
            };
            if (self.register)(
                listener,
                c"object:state-changed:focused".as_ptr(),
                std::ptr::null_mut(),
            ) == 0
            {
                return Err("could not activate accessibility bridge".into());
            }
            Ok(client)
        }
    }

    fn wait_application(&self, root: Object, pid: u32, deadline: Instant) -> Result<(), String> {
        unsafe {
            loop {
                (self.clear_cache)(root);
                let count = (self.count)(root, std::ptr::null_mut());
                if !(0..=128).contains(&count) {
                    return Err(
                        "accessible application count is unavailable or exceeds the limit".into(),
                    );
                }
                for index in 0..count {
                    if Instant::now() >= deadline {
                        return Err("accessible application activation timed out".into());
                    }
                    let app = (self.child)(root, index, std::ptr::null_mut());
                    if app.is_null() {
                        continue;
                    }
                    let matches = (self.pid)(app, std::ptr::null_mut()) == pid;
                    (self.unref)(app);
                    if matches {
                        return Ok(());
                    }
                }
                if Instant::now() >= deadline {
                    return Err("active application did not publish accessible text".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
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

    fn active_window(
        &self,
        application: Object,
        retained: &mut usize,
        deadline: Instant,
    ) -> Result<Option<Object>, String> {
        unsafe {
            (self.clear_cache)(application);
            let count = (self.count)(application, std::ptr::null_mut());
            if !(0..=2048).contains(&count) || *retained + count as usize > 4096 {
                return Err("accessible window lookup exceeded its object limit".into());
            }
            let mut active = None;
            for index in 0..count {
                if Instant::now() >= deadline {
                    return Err("accessible window lookup timed out".into());
                }
                let window = (self.child)(application, index, std::ptr::null_mut());
                if window.is_null() {
                    continue;
                }
                *retained += 1;
                // Applications can retain FOCUSED controls in every inactive
                // window. Chromium also shares a PID with its installed webapps
                // and popup roots. Select the ACTIVE top-level window before
                // traversing any controls; names, text and geometry are not
                // window identity (Wayland may report local coordinates only).
                // The application root's direct children are its top-level
                // surfaces. Do not require a FRAME/WINDOW role: Qt can expose
                // an ordinary top-level QWidget as FILLER.
                if self.state_has(window, &[1]) {
                    if active.is_some() {
                        return Err("accessible active window is ambiguous".into());
                    }
                    active = Some(window);
                }
            }
            Ok(active)
        }
    }

    fn snapshot(&self, target: TextTarget) -> Result<Snapshot, String> {
        self.read_selected(target, SelectionCheck::None)
    }

    fn caret_object(&self, root: Object) -> Result<AccessibleRef, String> {
        let mut current = AccessibleRef {
            object: root,
            release: None,
        };
        let deadline = Instant::now() + Duration::from_millis(500);
        unsafe {
            for _ in 0..16 {
                let object = current.object;
                if Instant::now() >= deadline
                    || !self.can_edit(object)
                    || matches!((self.role)(object, std::ptr::null_mut()), 40 | 60)
                {
                    return Err("editable caret container is unavailable".into());
                }
                let text = (self.text)(object);
                if text.is_null() {
                    return Err("caret container has no text interface".into());
                }
                let cursor = (self.cursor)(text, std::ptr::null_mut());
                let count = (self.length)(text, std::ptr::null_mut());
                if !(0..=8192).contains(&count) || !(0..=count).contains(&cursor) {
                    return Err("caret container exceeds limit or has no caret".into());
                }
                // Block editors such as CodeMirror expose U+FFFC placeholders
                // in their focused container. Hypertext links identify the
                // child at the actual caret; never guess by child index/text.
                let offset = if cursor == count { cursor - 1 } else { cursor };
                if offset < 0 || (self.character)(text, offset, std::ptr::null_mut()) != 0xfffc {
                    return Ok(current);
                }
                let hypertext = (self.hypertext)(object);
                if hypertext.is_null() {
                    return Err("embedded text has no accessible caret link".into());
                }
                let index = (self.link_index)(hypertext, offset, std::ptr::null_mut());
                if !(0..4096).contains(&index) {
                    return Err("embedded text caret link is unavailable".into());
                }
                let link = (self.link)(hypertext, index, std::ptr::null_mut());
                if link.is_null() {
                    return Err("embedded text caret link is unavailable".into());
                }
                let child = (self.link_object)(link, 0, std::ptr::null_mut());
                (self.unref)(link);
                if child.is_null() || child == object {
                    return Err("embedded text caret link is invalid".into());
                }
                let child = AccessibleRef {
                    object: child,
                    release: Some(self.unref),
                };
                if (self.text)(child.object).is_null() {
                    // An inline image has no editable caret of its own. Keep
                    // the parent and its actual caret, including immediately
                    // before the image. Its U+FFFC marker remains opaque and
                    // cannot be included in a replacement range below.
                    return Ok(current);
                }
                // Chromium alternates between zero selections and a zero-
                // length selection for a range inside one embedded block.
                // Both are valid, but a selection spanning another block is
                // not. Check every ancestor, including nested block editors.
                match (self.selections)(text, std::ptr::null_mut()) {
                    0 => {}
                    1 => {
                        let selection = self
                            .reported_selection(text)
                            .ok_or("embedded editor selection is unavailable")?;
                        if selection.start < selection.end
                            && ((self.link_index)(hypertext, selection.start, std::ptr::null_mut())
                                != index
                                || (self.link_index)(
                                    hypertext,
                                    selection.end - 1,
                                    std::ptr::null_mut(),
                                ) != index)
                        {
                            return Err("selection spans another editable block".into());
                        }
                    }
                    _ => return Err("embedded editor selection is ambiguous".into()),
                }
                current = child;
            }
        }
        Err("embedded text caret exceeds nesting limit".into())
    }

    fn can_edit(&self, object: Object) -> bool {
        unsafe {
            (self.clear_cache)(object);
            let state = (self.state)(object);
            if state.is_null() {
                return false;
            }
            let has = |flag| (self.contains)(state, flag) != 0;
            // GTK 4 exposes SENSITIVE without ENABLED; Writer does the
            // reverse. Both still have to expose EDITABLE and a live FOCUSED
            // caret. An explicitly READ_ONLY field is never writable.
            let result = has(7) && (has(8) || has(24)) && !has(43);
            (self.unref)(state);
            result
        }
    }

    fn toolkit(&self, application: Object) -> Toolkit {
        unsafe {
            // ToolkitName is only available on the application root.
            let name = (self.toolkit)(application, std::ptr::null_mut());
            if name.is_null() {
                return Toolkit::Standard;
            }
            let bytes = std::slice::from_raw_parts(name.cast::<u8>(), libc::strnlen(name, 32));
            let toolkit = if bytes.eq_ignore_ascii_case(b"qt") {
                Toolkit::Qt
            } else if bytes.eq_ignore_ascii_case(b"gecko") {
                Toolkit::Gecko
            } else {
                Toolkit::Standard
            };
            (self.free)(name.cast());
            toolkit
        }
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

    fn read_selected(
        &self,
        target: TextTarget,
        selected: SelectionCheck,
    ) -> Result<Snapshot, String> {
        self.read_with_offsets(target, selected)
            .map(|(snapshot, _)| snapshot)
    }

    fn read_with_offsets(
        &self,
        target: TextTarget,
        selected: SelectionCheck,
    ) -> Result<(Snapshot, TextOffsets), String> {
        let TextTarget {
            object,
            focus_root,
            window,
            toolkit,
        } = target;
        unsafe {
            // Field FOCUSED alone does not prove desktop focus. Retain this
            // window through review and revalidate it before every read/write.
            if !self.state_has(window, &[1]) {
                return Err("source accessible window is no longer active".into());
            }
            // Refuse terminal/password roles and existing selections.
            if !self.state_has(focus_root, &[12])
                || !self.can_edit(focus_root)
                || (object != focus_root && self.caret_object(focus_root)?.object != object)
                || !self.can_edit(object)
                || matches!((self.role)(object, std::ptr::null_mut()), 40 | 60)
            {
                return Err("field does not expose plain editable text".into());
            }
            let text = (self.text)(object);
            if text.is_null() || !self.has_selection(text, selected) {
                return Err("field is unavailable or has a selection".into());
            }
            if object != focus_root && matches!(selected, SelectionCheck::None) {
                let root_text = (self.text)(focus_root);
                if root_text.is_null() || !self.has_selection(root_text, SelectionCheck::None) {
                    return Err("editor has a selection across text blocks".into());
                }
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
            let (value, offsets) = decode_text(value, count as usize, toolkit)?;
            if is_masked_text(&value) {
                return Err("field exposes masked text".into());
            }
            // Preserve opaque inline-object markers in the snapshot so text
            // around them stays addressable. The edit guard rejects changing
            // a marker before selection, deletion or input-method mutation.
            if value
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
                || (self.cursor)(text, std::ptr::null_mut()) != cursor
                || !self.has_selection(text, selected)
                || !self.state_has(window, &[1])
                || !self.state_has(focus_root, &[12])
            {
                return Err("field changed during read".into());
            }
            let cursor = offsets
                .to_byte(&value, cursor as usize)
                .ok_or("invalid accessible cursor")?;
            Ok((Snapshot::new(value, cursor)?, offsets))
        }
    }

    fn paste_range(
        &self,
        target: TextTarget,
        pid: u32,
        original: &Snapshot,
        desired: &Snapshot,
        offsets: TextOffsets,
    ) -> Result<(), String> {
        let object = target.object;
        let (range, replacement) = original.edit_before_cursor(desired)?;
        if range.is_empty() {
            return Err("paste replacement requires a nonempty selection".into());
        }
        let focus = hyprcorrect_platform::linux::focus::query_active_window()
            .filter(|focus| focus.pid == pid)
            .ok_or("source window is no longer focused")?;
        let mut clipboard = super::paste::Clipboard::prepare(replacement)?;
        if self.snapshot(target)? != *original {
            return Err("field changed before selection".into());
        }
        let selected = Selection {
            start: offsets
                .byte_to_offset(&original.text, range.start)
                .ok_or("invalid selection start")?,
            end: offsets
                .byte_to_offset(&original.text, range.end)
                .ok_or("invalid selection end")?,
        };
        let text = unsafe { (self.text)(object) };
        if unsafe { (self.add_selection)(text, selected.start, selected.end, std::ptr::null_mut()) }
            == 0
        {
            return Err("application refused exact-range selection".into());
        }
        let verify = |check| -> Result<(), String> {
            let actual = self.read_selected(target, check)?;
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
            } else if target.object != target.focus_root {
                // The container expresses selection in embedded-object units.
                // Confirm the actual selected bytes, including block boundaries.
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
                if self.snapshot(target).is_ok_and(|s| s == *desired) {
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

    fn find(&self, pid: u32) -> Result<Field, String> {
        let deadline = Instant::now() + Duration::from_millis(1200);
        unsafe {
            let root = (self.desktop)(0);
            if root.is_null() {
                return Err("accessible desktop is unavailable".into());
            }
            // Publication can follow client activation asynchronously. Keep
            // this wait inside the same total field-lookup time budget.
            let mut retained = 1; // desktop root, including any activation retries
            loop {
                self.wait_application(root, pid, deadline)?;
                let applications = (self.count)(root, std::ptr::null_mut());
                if !(0..=128).contains(&applications) {
                    return Err(
                        "accessible application count is unavailable or exceeds the limit".into(),
                    );
                }
                for index in 0..applications {
                    if retained >= 4096 || Instant::now() >= deadline {
                        return Err("accessible application lookup exceeded its limits".into());
                    }
                    let app = (self.child)(root, index, std::ptr::null_mut());
                    retained += usize::from(!app.is_null());
                    if app.is_null() || (self.pid)(app, std::ptr::null_mut()) != pid {
                        continue;
                    }
                    let toolkit = self.toolkit(app);
                    let Some(window) = self.active_window(app, &mut retained, deadline)? else {
                        continue;
                    };
                    let mut stack = vec![(window, 0, false)];
                    while let Some((object, depth, spreadsheet)) = stack.pop() {
                        if Instant::now() >= deadline {
                            return Err("accessible field lookup timed out".into());
                        }
                        let role = (self.role)(object, std::ptr::null_mut());
                        let spreadsheet = spreadsheet || role == 92; // DOCUMENT_SPREADSHEET
                        let focused = self.state_has(object, &[12]);
                        if focused {
                            if role == 60 {
                                return Err("terminal screens require an editor integration".into());
                            }
                            // Unsupported/protected/selected fields are acquisition
                            // failures, not empty editors. Never manufacture a
                            // snapshot that tells the user "Nothing to correct".
                            // Qt editable combo boxes focus both their container
                            // and child line edit. The container has no Text
                            // interface; continue into it to find the actual caret.
                            // Protected or readable-but-rejected fields still stop
                            // acquisition immediately.
                            // Browser documents can remain FOCUSED while their
                            // address bar or an embedded editor owns the caret.
                            // Descend through non-editable document containers;
                            // ordinary read-only text controls still refuse here.
                            let container = matches!(role, 23 | 39 | 46 | 49 | 82 | 94 | 95)
                                && !self.state_has(object, &[7]);
                            if role == 40 || (!container && !(self.text)(object).is_null()) {
                                let target = TextTarget {
                                    object: self.caret_object(object)?.into_raw(),
                                    focus_root: object,
                                    window,
                                    toolkit,
                                };
                                let (snapshot, offsets) =
                                    self.read_with_offsets(target, SelectionCheck::None)?;
                                return Ok(Field {
                                    target,
                                    snapshot,
                                    offsets,
                                    // Spreadsheet cell editors can expose a text
                                    // buffer whose native accessibility mutations
                                    // do not mark the cell for commit. Pasting uses
                                    // their normal edit/commit notifications.
                                    prefer_paste: spreadsheet,
                                });
                            }
                        }
                        if depth >= MAX_TREE_DEPTH {
                            continue;
                        }
                        let children = (self.count)(object, std::ptr::null_mut());
                        if !(0..=2048).contains(&children) {
                            // A stale menu or a virtualized table must not prevent
                            // discovery of a valid focused editor in another branch.
                            continue;
                        }
                        if retained + children as usize > 4096 {
                            return Err("accessible field lookup exceeded its object limit".into());
                        }
                        for i in (0..children).rev() {
                            if Instant::now() >= deadline {
                                return Err("accessible child lookup timed out".into());
                            }
                            let child = (self.child)(object, i, std::ptr::null_mut());
                            if !child.is_null() {
                                retained += 1;
                                stack.push((child, depth + 1, spreadsheet));
                            }
                        }
                    }
                }
                if Instant::now() >= deadline || retained >= 4096 {
                    return Err(
                        "no focused accessible field was found within the lookup limits".into(),
                    );
                }
                // A newly activated tree can arrive before its focused field.
                // Retry acquisition only, within the original time/reference caps.
                // An acquired-but-rejected field and any write are never retried.
                std::thread::sleep(Duration::from_millis(20));
            }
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
    let _client = api.activate()?;
    let Field {
        target,
        snapshot: original,
        offsets,
        prefer_paste,
    } = api.find(pid)?;
    let TextTarget {
        object, toolkit, ..
    } = target;
    write_frame(&mut std::io::stdout(), &original, PROBE_TIMEOUT)?;
    let desired = read_frame(&mut std::io::stdin(), SESSION_TIMEOUT)?;
    // SINGLE_LINE is a property of the source field, not a promise from
    // the provider/review. Validate the desired state before any mutation.
    // Without a non-BMP character, scalar and UTF-16 counts are identical.
    // Bound both encodings before mutation, including newly inserted emoji.
    let single_line = api.state_has(target.focus_root, &[26])
        || (!api.state_has(target.focus_root, &[17])
            && !api.state_has(object, &[17])
            && !original.text.contains('\n'));
    if desired.text.encode_utf16().count() > 8192
        || desired
            .text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        || (single_line && desired.text.chars().any(char::is_control))
    {
        return Err("replacement exceeds this field's limits".into());
    }
    let (range, replacement) = original.edit_before_cursor(&desired)?;
    if original.text[range.clone()].contains('\u{fffc}') || replacement.contains('\u{fffc}') {
        return Err("replacement would change an embedded object".into());
    }
    if object != target.focus_root
        && (original.text[range.clone()].contains('\n') || replacement.contains('\n'))
    {
        // A paste must not split/join the paragraph object retained for apply.
        // Existing soft line breaks outside the actual edit may stay intact.
        return Err("replacement crosses an embedded text boundary".into());
    }
    if api.snapshot(target)? != original {
        return Err("text or caret changed; correction cancelled".into());
    }
    if desired == original {
        return write_frame(&mut std::io::stdout(), &original, APPLY_TIMEOUT);
    }
    // The accessible object provides field identity across review focus
    // changes. A fresh matching Fcitx transaction can now perform the edit.
    if let Some(result) = super::fcitx::apply_accessible(&original, &desired, || {
        if api.snapshot(target)? != original {
            return Err("field changed before input-method replacement".into());
        }
        Ok(())
    }) {
        result?;
        let actual = api.snapshot(target)?;
        return write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT);
    }
    let value = CString::new(replacement).map_err(|_| "invalid replacement")?;
    // Qt resizes a decoded QString to this length rather than accepting the
    // specified UTF-8 byte count. Source offsets alone cannot identify this
    // convention, particularly when introducing the first non-ASCII character.
    let insertion_length = if matches!(toolkit, Toolkit::Qt) {
        replacement.encode_utf16().count()
    } else {
        replacement.len()
    } as c_int;
    unsafe {
        let editable = (api.editable)(object);
        // Gecko advertises EditableText but currently acknowledges these
        // mutations without performing them. Use the verified selection/paste
        // transaction, as with Text-only browser fields.
        if prefer_paste || editable.is_null() || matches!(toolkit, Toolkit::Gecko) {
            api.paste_range(target, pid, &original, &desired, offsets)?;
            let actual = api.snapshot(target)?;
            return write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT);
        }
        let start = offsets
            .byte_to_offset(&original.text, range.start)
            .ok_or("invalid deletion start")?;
        let end = offsets
            .byte_to_offset(&original.text, range.end)
            .ok_or("invalid deletion end")?;
        if start != end && (api.delete)(editable, start, end, std::ptr::null_mut()) == 0 {
            return Err("application refused the range deletion".into());
        }
        let mut deleted = original.text.clone();
        deleted.replace_range(range.clone(), "");
        let (after_delete, deleted_offsets) =
            api.read_with_offsets(target, SelectionCheck::None)?;
        if after_delete.text != deleted {
            return Err("application did not confirm range deletion; inspect the field".into());
        }
        // EditableText.DeleteText does not promise to move the caret. Qt line
        // edits, for example, leave it at the end. Verify the exact remaining
        // text, then explicitly position and verify the same object's caret.
        let text = (api.text)(object);
        let start = deleted_offsets
            .byte_to_offset(&deleted, range.start)
            .ok_or("invalid insertion position")?;
        if text.is_null()
            || (api.set_cursor)(text, start, std::ptr::null_mut()) == 0
            || api.snapshot(target)? != Snapshot::new(deleted, range.start)?
        {
            return Err("application did not confirm insertion position; inspect the field".into());
        }
        if !replacement.is_empty()
            && (api.insert)(
                editable,
                start,
                value.as_ptr(),
                insertion_length,
                std::ptr::null_mut(),
            ) == 0
        {
            return Err("application refused insertion after deletion; inspect the field".into());
        }
        // Insertion can introduce the first non-BMP character. Re-read the
        // actual field to establish its units before restoring the caret.
        let (inserted, offsets) = api.read_with_offsets(target, SelectionCheck::None)?;
        if inserted.text != desired.text {
            return Err("application did not confirm insertion; inspect the field".into());
        }
        let text = (api.text)(object);
        let cursor = offsets
            .byte_to_offset(&desired.text, desired.cursor)
            .ok_or("invalid replacement cursor")?;
        if text.is_null() || (api.set_cursor)(text, cursor, std::ptr::null_mut()) == 0 {
            return Err("text changed, but the application refused the cursor position".into());
        }
    }
    let actual = api.snapshot(target)?;
    write_frame(&mut std::io::stdout(), &actual, APPLY_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::{TextOffsets, Toolkit, decode_text, is_masked_text};

    #[test]
    fn common_password_masks_are_not_correction_sources() {
        for value in ["•", "••••••", "●●●●", "*****"] {
            assert!(is_masked_text(value));
        }
        for value in ["", "• list item", "*emphasis*", "one teh suffix"] {
            assert!(!is_masked_text(value));
        }
    }

    #[test]
    fn gecko_padding_is_decoded_without_removing_real_document_boms() {
        let original = "\u{feff}😀\u{feff} café 👩\u{200d}💻";
        let padded: String = original
            .chars()
            .flat_map(|c| std::iter::once(c).chain((c.len_utf16() == 2).then_some('\u{feff}')))
            .collect();
        let (decoded, offsets) = decode_text(
            padded.clone(),
            original.encode_utf16().count(),
            Toolkit::Gecko,
        )
        .unwrap();
        assert_eq!(decoded, original);
        assert_eq!(offsets, TextOffsets::Utf16);
        // The same bytes are literal document contents in other toolkits.
        assert_eq!(
            decode_text(padded.clone(), padded.chars().count(), Toolkit::Standard)
                .unwrap()
                .0,
            padded
        );
        assert!(decode_text("😀".into(), 2, Toolkit::Gecko).is_err());
        assert!(decode_text("😀\u{feff}".into(), 100, Toolkit::Gecko).is_err());
    }

    #[test]
    fn accessible_offsets_match_reported_units_and_reject_partial_characters() {
        let text = "😀 café teh";
        let chars = TextOffsets::from_count(text, text.chars().count()).unwrap();
        let utf16 = TextOffsets::from_count(text, text.encode_utf16().count()).unwrap();
        assert_eq!(chars, TextOffsets::Characters);
        assert_eq!(utf16, TextOffsets::Utf16);
        for byte in (0..=text.len()).filter(|byte| text.is_char_boundary(*byte)) {
            for offsets in [chars, utf16] {
                assert_eq!(
                    offsets.to_byte(text, offsets.byte_to_offset(text, byte).unwrap() as usize),
                    Some(byte)
                );
            }
        }
        assert_eq!(utf16.to_byte(text, 1), None); // Half of an emoji's surrogate pair.
        assert_eq!(utf16.byte_to_offset(text, 1), None); // Middle of its UTF-8 encoding.
        assert_eq!(chars.to_byte(text, 100), None);
        assert_eq!(TextOffsets::from_count(text, 100), None);
        assert_eq!(
            TextOffsets::from_count("", 0),
            Some(TextOffsets::Characters)
        );
        assert_eq!(TextOffsets::from_count("", 1), None);
    }
}
