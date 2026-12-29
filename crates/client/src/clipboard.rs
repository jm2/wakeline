// SPDX-License-Identifier: GPL-3.0-or-later
//! Lightweight platform clipboard text reader for pasting into menu text fields
//! (such as host addresses in Join LAN game) without adding external crate
//! dependencies.

/// Cap clipboard reads so pasting a huge text blob into a short single-line
/// field never stalls a frame.
#[cfg_attr(target_os = "android", allow(dead_code))]
const MAX_CLIPBOARD_BYTES: usize = 4096;

/// Read plain UTF-8 text from the system clipboard, if available.
pub(crate) fn read_text() -> Option<String> {
    platform_read_text()
}

/// Extract the first non-empty trimmed line from clipboard text so multi-line
/// copies (for example an address plus certificate line) paste cleanly into a
/// single-line field.
pub(crate) fn first_line_trimmed(raw: &str) -> &str {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

#[cfg(target_os = "macos")]
fn platform_read_text() -> Option<String> {
    use std::ffi::{c_char, c_void};

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *const c_void;
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSPasteboardTypeString: *const c_void;
    }

    struct AutoreleasePool(*mut c_void);
    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was returned by `objc_autoreleasePoolPush` on this thread.
                unsafe { objc_autoreleasePoolPop(self.0) };
            }
        }
    }

    type MsgSend0 = unsafe extern "C" fn(*const c_void, *const c_void) -> *mut c_void;
    type MsgSend1 =
        unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> *mut c_void;
    type MsgSendCstr = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_char;

    // SAFETY: Standard Objective-C runtime calls into AppKit's `NSPasteboard`.
    // Each `objc_msgSend` cast uses the exact non-variadic selector signature
    // required by the arm64 and x86_64 Apple ABIs.
    unsafe {
        let _pool = AutoreleasePool(objc_autoreleasePoolPush());
        let cls = objc_getClass(c"NSPasteboard".as_ptr());
        if cls.is_null() {
            return None;
        }
        let msg_send: unsafe extern "C" fn() = objc_msgSend;
        let send0 = std::mem::transmute::<unsafe extern "C" fn(), MsgSend0>(msg_send);
        let send1 = std::mem::transmute::<unsafe extern "C" fn(), MsgSend1>(msg_send);
        let send_cstr = std::mem::transmute::<unsafe extern "C" fn(), MsgSendCstr>(msg_send);

        let pb = send0(cls, sel_registerName(c"generalPasteboard".as_ptr()));
        if pb.is_null() {
            return None;
        }
        let string_type = NSPasteboardTypeString;
        if string_type.is_null() {
            return None;
        }
        let ns_str = send1(
            pb.cast_const(),
            sel_registerName(c"stringForType:".as_ptr()),
            string_type,
        );
        if ns_str.is_null() {
            return None;
        }
        let c_str = send_cstr(
            ns_str.cast_const(),
            sel_registerName(c"UTF8String".as_ptr()),
        );
        if c_str.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < MAX_CLIPBOARD_BYTES && *c_str.add(len) != 0 {
            len += 1;
        }
        let bytes = std::slice::from_raw_parts(c_str.cast::<u8>(), len);
        Some(utf8_prefix_lossy(bytes))
    }
}

#[cfg(windows)]
fn platform_read_text() -> Option<String> {
    use std::ffi::c_void;
    use std::ptr;

    const CF_UNICODETEXT: u32 = 13;
    const MAX_UTF16_UNITS: usize = MAX_CLIPBOARD_BYTES / 2;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(hmem: *mut c_void) -> *const c_void;
        fn GlobalUnlock(hmem: *mut c_void) -> i32;
        fn GlobalSize(hmem: *mut c_void) -> usize;
    }

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Paired with a successful `OpenClipboard`.
            unsafe {
                CloseClipboard();
            }
        }
    }

    struct LockGuard(*mut c_void);
    impl Drop for LockGuard {
        fn drop(&mut self) {
            // SAFETY: Paired with a successful `GlobalLock`.
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    // SAFETY: Standard Win32 clipboard sequence; RAII guards guarantee both
    // `GlobalUnlock` and `CloseClipboard` run before returning.
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let _clip = ClipboardGuard;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return None;
        }
        let alloc_units = GlobalSize(handle) / std::mem::size_of::<u16>();
        if alloc_units == 0 {
            return None;
        }
        let max_units = MAX_UTF16_UNITS.min(alloc_units);
        let ptr = GlobalLock(handle).cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        let _lock = LockGuard(handle);
        let mut len = 0usize;
        while len < max_units && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        Some(String::from_utf16_lossy(slice))
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
enum ToolOutcome {
    Ok(String),
    Failed,
    TimedOut,
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
fn platform_read_text() -> Option<String> {
    let mut cmds: Vec<(&str, &[&str])> = Vec::new();
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        cmds.push(("wl-paste", &["--no-newline", "--type", "text/plain"]));
        cmds.push(("wl-paste", &["--no-newline"]));
    }
    if std::env::var_os("DISPLAY").is_some() {
        cmds.push(("xclip", &["-o", "-selection", "clipboard"]));
        cmds.push(("xsel", &["--clipboard", "--output"]));
    }
    for (prog, args) in cmds {
        match run_clipboard_tool(prog, args) {
            ToolOutcome::Ok(text) => return Some(text),
            ToolOutcome::Failed => {}
            // Abort the fallback chain if a clipboard provider hangs so we
            // never stall multiple timeouts in a single frame.
            ToolOutcome::TimedOut => return None,
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
fn run_clipboard_tool(prog: &str, args: &[&str]) -> ToolOutcome {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    let Ok(mut child) = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return ToolOutcome::Failed;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return ToolOutcome::Failed;
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout
            .take(MAX_CLIPBOARD_BYTES as u64)
            .read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let Ok(bytes) = rx.recv_timeout(Duration::from_millis(150)) else {
        let _ = child.kill();
        let _ = child.wait();
        return ToolOutcome::TimedOut;
    };
    let ok = match child.try_wait() {
        Ok(Some(status)) => status.success(),
        _ => {
            let deadline = std::time::Instant::now() + Duration::from_millis(20);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                }
            }
        }
    };
    if !ok && bytes.len() < MAX_CLIPBOARD_BYTES {
        return ToolOutcome::Failed;
    }
    ToolOutcome::Ok(utf8_prefix_lossy(&bytes))
}

#[cfg(target_os = "android")]
fn platform_read_text() -> Option<String> {
    None
}

/// Decode a possibly length-capped UTF-8 byte slice without turning a split
/// trailing multi-byte character into a replacement character.
#[cfg_attr(any(windows, target_os = "android"), allow(dead_code))]
fn utf8_prefix_lossy(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(e) if e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_trimmed_picks_first_non_empty_line() {
        assert_eq!(first_line_trimmed("  192.168.1.20  "), "192.168.1.20");
        assert_eq!(
            first_line_trimmed("\n\r\n  192.168.1.20:47420 \nCertificate 1234"),
            "192.168.1.20:47420"
        );
        assert_eq!(first_line_trimmed("   \n\t\n  "), "");
    }

    #[test]
    fn utf8_prefix_lossy_drops_split_trailing_sequence() {
        let s = "hello é";
        let bytes = s.as_bytes();
        // Cut right in the middle of the 2-byte UTF-8 sequence for 'é'.
        assert_eq!(utf8_prefix_lossy(&bytes[..bytes.len() - 1]), "hello ");
        assert_eq!(utf8_prefix_lossy(bytes), "hello é");
    }
}
