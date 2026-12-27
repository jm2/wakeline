// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows-specific render workarounds.
//!
//! Qualcomm's proprietary Windows Adreno Vulkan ICD (`qcvkarm64xum.dll`,
//! verified through driver 31.0.187.1) creates its DXGI swapchain via
//! `IDXGIFactory2::CreateSwapChainForHwnd` without calling
//! `IDXGIFactory::MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)`.
//! Because `DXGI_MWA_NO_ALT_ENTER` is unset, `dxgi.dll` installs a
//! thread-local `WH_GETMESSAGE` hook (`SwapChainWindowEventHook`) on the
//! window's thread that hijacks `Alt+Enter` (`WM_SYSKEYDOWN` + `VK_RETURN`
//! with `KF_ALTDOWN`) into DXGI exclusive fullscreen, racing the game's own
//! borderless-fullscreen toggle and causing DXGI to call `SetWindowLongW`
//! inside `Present1` on minimize or focus loss.
//!
//! Installing our own thread-local `WH_GETMESSAGE` hook after DXGI creates
//! its swapchain places us ahead of `SwapChainWindowEventHook` in Windows'
//! LIFO hook chain. Rewriting that one message from `WM_SYSKEYDOWN` to
//! `WM_KEYDOWN` prevents DXGI from seeing it while `winit` still delivers
//! the `Alt+Enter` key press to the game's fullscreen shortcut.

use std::ffi::c_void;
use std::ptr;

use bevy::app::SubApp;
use bevy::prelude::*;
use bevy::render::view::{ExtractedWindow, SurfaceData, prepare_windows};
use bevy::render::{Extract, ExtractSchedule, Render};
use bevy::window::WindowFocused;

const WH_GETMESSAGE: i32 = 3;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const VK_RETURN: usize = 0x0D;
/// Bit 29 of `lParam` (`KF_ALTDOWN`): Alt was held when the key was pressed.
const KF_ALTDOWN_BIT: isize = 1 << 29;

#[repr(C)]
struct Point {
    _x: i32,
    _y: i32,
}

#[repr(C)]
struct Msg {
    _hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    _time: u32,
    _pt: Point,
}

type HookProc = unsafe extern "system" fn(code: i32, wparam: usize, lparam: isize) -> isize;

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: HookProc,
        hmod: *mut c_void,
        dw_thread_id: u32,
    ) -> *mut c_void;
    fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
    fn CallNextHookEx(hhk: *mut c_void, n_code: i32, wparam: usize, lparam: isize) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

/// Whether `msg` is the `Alt+Enter` system keydown that `dxgi.dll`'s
/// `SwapChainWindowEventHook` intercepts to enter DXGI exclusive fullscreen.
fn should_rewrite_alt_enter(message: u32, wparam: usize, lparam: isize) -> bool {
    message == WM_SYSKEYDOWN && wparam == VK_RETURN && (lparam & KF_ALTDOWN_BIT) != 0
}

/// Thread-local `WH_GETMESSAGE` callback that rewrites `Alt+Enter` from
/// `WM_SYSKEYDOWN` to `WM_KEYDOWN` before DXGI's hook sees it.
///
/// Rewrites unconditionally (not only on `PM_REMOVE`) because DXGI's hook
/// does not check `wparam` either.
unsafe extern "system" fn alt_enter_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code >= 0 && lparam != 0 {
        // SAFETY: For `WH_GETMESSAGE` with `code >= 0`, Windows passes a
        // valid mutable pointer to the retrieved `MSG` in `lparam`.
        let msg = unsafe { &mut *(lparam as *mut Msg) };
        if should_rewrite_alt_enter(msg.message, msg.wparam, msg.lparam) {
            msg.message = WM_KEYDOWN;
        }
    }
    // SAFETY: Forwarding to the next hook in the chain with a null handle is
    // documented by Win32 (`hhk` is ignored).
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// Owns the main-thread `WH_GETMESSAGE` hook; unhooks it on drop.
///
/// Holds a raw pointer so it is `!Send` and `!Sync`, ensuring Bevy only runs
/// its system and `Drop` on the main (winit) thread that owns the HWND.
struct DxgiAltEnterGuard {
    hook: *mut c_void,
    attempted: bool,
}

impl Default for DxgiAltEnterGuard {
    fn default() -> Self {
        Self {
            hook: ptr::null_mut(),
            attempted: false,
        }
    }
}

impl DxgiAltEnterGuard {
    fn install_or_reinstall(&mut self) {
        self.attempted = true;
        self.unhook();
        // SAFETY: Installing a thread-local `WH_GETMESSAGE` hook on the
        // current thread requires `hmod == NULL` and a valid `HookProc`.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_GETMESSAGE,
                alt_enter_hook,
                ptr::null_mut(),
                GetCurrentThreadId(),
            )
        };
        if hook.is_null() {
            warn!("Couldn't install Windows Alt+Enter guard hook");
        } else {
            self.hook = hook;
        }
    }

    fn unhook(&mut self) {
        if !self.hook.is_null() {
            // SAFETY: `self.hook` came from `SetWindowsHookExW` on this
            // thread and is cleared immediately so it is never unhooked twice.
            unsafe {
                UnhookWindowsHookEx(self.hook);
            }
            self.hook = ptr::null_mut();
        }
    }
}

impl Drop for DxgiAltEnterGuard {
    fn drop(&mut self) {
        self.unhook();
    }
}

/// Set during `ExtractSchedule` whenever any window regains focus.
///
/// Reinstalling on focus gain closes the gap where `prepare_windows`
/// reconfigures a swapchain on `CurrentSurfaceTexture::Outdated` (e.g.
/// monitor wake, HDR/display switch, DWM reset) without `size_changed` or
/// `present_mode_changed`, which can re-register DXGI's `WH_GETMESSAGE` hook
/// ahead of ours before the user returns and presses `Alt+Enter`.
#[derive(Resource, Default)]
struct FocusRegained(bool);

fn extract_window_focus_regained(
    mut events: Extract<MessageReader<WindowFocused>>,
    mut regained: ResMut<FocusRegained>,
) {
    if events.read().any(|e| e.focused) {
        regained.0 = true;
    }
}

/// Registers the main-thread `WH_GETMESSAGE` guard on `render_app`.
///
/// Only called after pipelined rendering has been disabled, so `RenderApp`
/// executes on the main/winit thread and `NonSendMut<DxgiAltEnterGuard>`
/// runs on the exact thread that owns the window.
pub(crate) fn install_dxgi_alt_enter_guard(render_app: &mut SubApp) {
    render_app
        .init_resource::<FocusRegained>()
        .world_mut()
        .insert_non_send(DxgiAltEnterGuard::default());
    render_app
        .add_systems(ExtractSchedule, extract_window_focus_regained)
        .add_systems(
            Render,
            keep_dxgi_alt_enter_hook_first.after(prepare_windows),
        );
}

/// Ensures our `WH_GETMESSAGE` hook sits ahead of DXGI's hook after swapchain
/// creation, reconfiguration, or focus regain.
fn keep_dxgi_alt_enter_hook_first(
    mut guard: NonSendMut<DxgiAltEnterGuard>,
    mut focus_regained: ResMut<FocusRegained>,
    windows: Query<(&ExtractedWindow, Has<SurfaceData>)>,
    added_surfaces: Query<(), Added<SurfaceData>>,
) {
    if !windows.iter().any(|(_, has_surface)| has_surface) {
        return;
    }
    let focus = std::mem::take(&mut focus_regained.0);
    let reconfigured = focus
        || !added_surfaces.is_empty()
        || windows
            .iter()
            .any(|(w, _)| w.size_changed || w.present_mode_changed);
    if !guard.attempted || reconfigured {
        guard.install_or_reinstall();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_alt_enter_syskeydown() {
        let alt_lparam = KF_ALTDOWN_BIT | (0x1C << 16) | 1;
        assert!(should_rewrite_alt_enter(
            WM_SYSKEYDOWN,
            VK_RETURN,
            alt_lparam
        ));

        // Plain Enter, Alt+F4, key-up, or WM_SYSKEYDOWN without KF_ALTDOWN
        // must pass through untouched.
        assert!(!should_rewrite_alt_enter(WM_KEYDOWN, VK_RETURN, alt_lparam));
        assert!(!should_rewrite_alt_enter(WM_SYSKEYDOWN, VK_RETURN, 1));
        assert!(!should_rewrite_alt_enter(WM_SYSKEYDOWN, 0x73, alt_lparam));
        assert!(!should_rewrite_alt_enter(0x0105, VK_RETURN, alt_lparam));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn win32_msg_layout_matches_abi() {
        assert_eq!(std::mem::size_of::<Msg>(), 48);
        assert_eq!(std::mem::offset_of!(Msg, message), 8);
        assert_eq!(std::mem::offset_of!(Msg, wparam), 16);
        assert_eq!(std::mem::offset_of!(Msg, lparam), 24);
    }
}
