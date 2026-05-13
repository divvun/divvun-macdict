//! Hand-rolled FFI for the private `DCS*` exports in
//! `/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/DictionaryServices.framework`.
//!
//! These symbols are exported (not just declared in private headers) so they
//! link cleanly. They are not part of the public Apple API, but they ship as
//! stable symbols on every macOS that has Dictionary.app and have been
//! documented by NSHipster, michaelchinen, etc.
//!
//! We avoid `objc2` here because all we need is the C surface — DCS* and the
//! handful of CoreFoundation helpers for string/URL marshalling.

#![allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    dead_code
)]

use std::ffi::{c_char, c_void};
use std::path::Path;

// --- Opaque CoreFoundation handle types ---

pub type CFAllocatorRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFURLRef = *const c_void;
pub type CFTypeRef = *const c_void;
pub type CFDataRef = *const c_void;

pub type CFIndex = isize;
pub type Boolean = u8;
pub type CFStringEncoding = u32;

pub const kCFStringEncodingUTF8: CFStringEncoding = 0x0800_0100;

// --- Opaque DCS handle types ---

pub type DCSDictionaryRef = *const c_void;
pub type DCSRecordRef = *const c_void;

// --- CoreFoundation imports ---

unsafe extern "C" {
    pub static kCFAllocatorDefault: CFAllocatorRef;

    pub fn CFRelease(cf: CFTypeRef);

    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: Boolean,
    ) -> CFStringRef;

    pub fn CFStringGetLength(s: CFStringRef) -> CFIndex;
    pub fn CFStringGetMaximumSizeForEncoding(
        length: CFIndex,
        encoding: CFStringEncoding,
    ) -> CFIndex;
    pub fn CFStringGetCString(
        s: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> Boolean;

    pub fn CFURLCreateFromFileSystemRepresentation(
        alloc: CFAllocatorRef,
        buffer: *const u8,
        buf_len: CFIndex,
        is_directory: Boolean,
    ) -> CFURLRef;

    pub fn CFArrayGetCount(array: CFArrayRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: CFIndex) -> *const c_void;
}

// --- DictionaryServices imports ---
//
// Signatures cross-checked against NSHipster (https://nshipster.com/dictionary-services/)
// and michaelchinen.com's Mac Dictionary Services API write-up. The 4-arg
// `DCSCopyRecordsForSearchString` shape is what these articles document; the
// last two args are recorded as "unknown" — passing NULL is the documented
// pattern that works for plain lookups.

unsafe extern "C" {
    pub fn DCSCopyAvailableDictionaries() -> CFArrayRef;

    pub fn DCSDictionaryCreate(url: CFURLRef) -> DCSDictionaryRef;

    pub fn DCSDictionaryGetName(dict: DCSDictionaryRef) -> CFStringRef;
    pub fn DCSDictionaryGetShortName(dict: DCSDictionaryRef) -> CFStringRef;

    pub fn DCSCopyRecordsForSearchString(
        dictionary: DCSDictionaryRef,
        search: CFStringRef,
        unknown1: *const c_void,
        unknown2: *const c_void,
    ) -> CFArrayRef;

    pub fn DCSRecordGetHeadword(record: DCSRecordRef) -> CFStringRef;
    pub fn DCSRecordGetTitle(record: DCSRecordRef) -> CFStringRef;
    pub fn DCSRecordGetAnchor(record: DCSRecordRef) -> CFStringRef;
    pub fn DCSRecordCopyData(record: DCSRecordRef) -> CFStringRef;
}

// --- Safe-ish helpers ---

/// Convert a Rust string slice to a CFStringRef. Caller owns and must release.
pub fn rust_str_to_cfstring(s: &str) -> CFStringRef {
    unsafe {
        CFStringCreateWithBytes(
            kCFAllocatorDefault,
            s.as_ptr(),
            s.len() as CFIndex,
            kCFStringEncodingUTF8,
            0,
        )
    }
}

/// Convert a CFStringRef to a Rust `String`. Returns `None` for null or on
/// encoding failure. Does NOT release the input.
pub fn cfstring_to_string(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe {
        let length = CFStringGetLength(s);
        if length == 0 {
            return Some(String::new());
        }
        let max_bytes = CFStringGetMaximumSizeForEncoding(length, kCFStringEncodingUTF8) + 1;
        let mut buf = vec![0u8; max_bytes as usize];
        let ok = CFStringGetCString(
            s,
            buf.as_mut_ptr() as *mut c_char,
            max_bytes,
            kCFStringEncodingUTF8,
        );
        if ok == 0 {
            return None;
        }
        // Trim to first NUL.
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8(buf[..nul].to_vec()).ok()
    }
}

/// Build a CFURL from a file system path. Caller owns and must release.
pub fn path_to_cfurl(path: &Path, is_directory: bool) -> CFURLRef {
    let bytes = path.as_os_str().as_encoded_bytes();
    unsafe {
        CFURLCreateFromFileSystemRepresentation(
            kCFAllocatorDefault,
            bytes.as_ptr(),
            bytes.len() as CFIndex,
            if is_directory { 1 } else { 0 },
        )
    }
}
