// SPDX-License-Identifier: GPL-3.0-or-later
//! What the game needs from Android's Java side, called through JNI. The
//! app has no Java code of its own (NativeActivity), so the calls go to
//! the platform's classes directly.

use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::{Once, OnceLock};

use bevy::android::{ANDROID_APP, android_activity::AndroidApp};
use bevy::app::AppExit;
use jni::objects::{Global, JObject};
use jni::{Env, JValue, jni_sig, jni_str};

const ANDROID_LOG_FATAL: c_int = 7;
const LOG_ID_CRASH: c_int = 4;
const LOG_TAG: &CStr = c"wakeline";
const MAX_FATAL_BYTES: usize = 2048;

static CRASH_HOOK: Once = Once::new();
static FIRST_FATAL: OnceLock<String> = OnceLock::new();

// Public NDK APIs in liblog and bionic libc (available since API 21/26).
#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    fn __android_log_buf_write(
        log_id: c_int,
        prio: c_int,
        tag: *const c_char,
        text: *const c_char,
    ) -> c_int;
}

unsafe extern "C" {
    fn android_set_abort_message(msg: *const c_char);
}

/// Truncates `msg` on a UTF-8 boundary and strips interior NULs so it fits
/// Android's logcat and bionic abort-message buffers.
fn sanitize_for_c(msg: &str) -> CString {
    let mut bytes = Vec::with_capacity(msg.len().min(MAX_FATAL_BYTES + 3));
    let mut truncated = false;
    for ch in msg.chars() {
        let ch = if ch == '\0' { ' ' } else { ch };
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf).as_bytes();
        if bytes.len() + encoded.len() > MAX_FATAL_BYTES {
            truncated = true;
            break;
        }
        bytes.extend_from_slice(encoded);
    }
    if truncated {
        bytes.extend_from_slice(b"...");
    }
    CString::new(bytes).expect("NUL bytes were stripped above")
}

/// Records a fatal panic or renderer error in Android's logcat (`main` and
/// `crash` buffers) and saves the first root-cause message so [`ExitGuard`]
/// can pass it to bionic's `android_set_abort_message` before aborting.
pub fn record_fatal(msg: &str) {
    let _ = FIRST_FATAL.set(msg.to_owned());
    let c_msg = sanitize_for_c(msg);
    // Safety: LOG_TAG and c_msg are valid NUL-terminated C strings.
    unsafe {
        __android_log_write(ANDROID_LOG_FATAL, LOG_TAG.as_ptr(), c_msg.as_ptr());
        // LOG_ID_CRASH persists for days in bug reports instead of rotating out
        // in ~90 s like LOG_ID_MAIN; ignore -EPERM if restricted on a device.
        __android_log_buf_write(
            LOG_ID_CRASH,
            ANDROID_LOG_FATAL,
            LOG_TAG.as_ptr(),
            c_msg.as_ptr(),
        );
    }
}

/// Installs a process-wide panic hook once so panics on any thread (including
/// Bevy's render thread) are persisted before [`ExitGuard`] terminates the app.
pub fn install_crash_reporting() {
    CRASH_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("<unnamed>");
            record_fatal(&format!("panic on thread '{name}': {info}"));
            prev(info);
        }));
    });
}

/// Android filters multicast out of Wi-Fi traffic to save power unless an
/// app holds one of these, and mDNS is multicast (ADR 0008). Dropping it
/// releases it.
pub struct MulticastLock {
    vm: jni::JavaVM,
    lock: Global<JObject<'static>>,
}

impl MulticastLock {
    /// `WifiManager.createMulticastLock(..).acquire()`. Needs the
    /// CHANGE_WIFI_MULTICAST_STATE permission, which the manifest asks for.
    pub fn acquire() -> Result<MulticastLock, String> {
        let ctx = ndk_context::android_context();
        // Safety: android-activity hands ndk-context the process's JavaVM,
        // which lives as long as the process.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
        let lock = vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                let raw = ctx.context() as jni::sys::jobject;
                // Safety: the context is a global reference to the
                // Application, which also lives as long as the process.
                let app = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let service = env.new_string("wifi")?;
                let wifi = env
                    .call_method(
                        &app,
                        jni_str!("getSystemService"),
                        jni_sig!((name: java.lang.String) -> java.lang.Object),
                        &[JValue::Object(&service)],
                    )?
                    .l()?;
                let tag = env.new_string("wakeline")?;
                let lock = env
                    .call_method(
                        &wifi,
                        jni_str!("createMulticastLock"),
                        jni_sig!((tag: java.lang.String) -> android.net.wifi.WifiManager::MulticastLock),
                        &[JValue::Object(&tag)],
                    )?
                    .l()?;
                // One acquire, one release, however often this is called.
                env.call_method(
                    &lock,
                    jni_str!("setReferenceCounted"),
                    jni_sig!((counted: bool) -> void),
                    &[JValue::Bool(false)],
                )?;
                env.call_method(&lock, jni_str!("acquire"), jni_sig!(() -> void), &[])?;
                env.new_global_ref(lock)
            })
            .map_err(|e| e.to_string())?;
        Ok(MulticastLock { vm, lock })
    }
}

impl Drop for MulticastLock {
    fn drop(&mut self) {
        let released = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                env.call_method(&self.lock, jni_str!("release"), jni_sig!(() -> void), &[])?;
                Ok(())
            });
        if let Err(e) = released {
            bevy::log::warn!("Couldn't release the Wi-Fi multicast lock: {e}");
        }
    }
}

const ACCESS_LOCAL_NETWORK: &str = "android.permission.ACCESS_LOCAL_NETWORK";
const LOCAL_NETWORK_PERMISSION_REQUEST_CODE: i32 = 4743;
const PERMISSION_GRANTED: i32 = 0;

static TARGET_SDK: OnceLock<i32> = OnceLock::new();

fn app_target_sdk(env: &mut Env, activity: &JObject) -> jni::errors::Result<Option<i32>> {
    if let Some(&v) = TARGET_SDK.get() {
        return Ok(Some(v));
    }
    let info = env
        .call_method(
            activity,
            jni_str!("getApplicationInfo"),
            jni_sig!(() -> android.content.pm.ApplicationInfo),
            &[],
        )?
        .l()?;
    if info.is_null() {
        return Ok(None);
    }
    let target = env
        .get_field(&info, jni_str!("targetSdkVersion"), jni_sig!(int))?
        .i()?;
    let _ = TARGET_SDK.set(target);
    Ok(Some(target))
}

/// Whether this app is allowed to use local-network sockets on Android.
///
/// Starting on Android 17 (API 37), apps targeting SDK 37+ need the runtime
/// `ACCESS_LOCAL_NETWORK` permission before LAN UDP/TCP traffic succeeds
/// (otherwise sockets fail with `EPERM`). On older Android versions or builds
/// targeting SDK 36 and below, `INTERNET` grants LAN access implicitly.
pub fn has_local_network_permission() -> bool {
    if AndroidApp::sdk_version() < 37 {
        return true;
    }
    let Some(app) = ANDROID_APP.get() else {
        return true;
    };
    // Safety: the process's JavaVM, which lives as long as the process.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    match vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        // Safety: a global reference to the activity, which `app` keeps.
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        if app_target_sdk(env, &activity)?.is_some_and(|sdk| sdk < 37) {
            return Ok(true);
        }
        let perm = env.new_string(ACCESS_LOCAL_NETWORK)?;
        let status = env
            .call_method(
                &activity,
                jni_str!("checkSelfPermission"),
                jni_sig!((permission: java.lang.String) -> int),
                &[JValue::Object(&perm)],
            )?
            .i()?;
        Ok(status == PERMISSION_GRANTED)
    }) {
        Ok(granted) => granted,
        Err(e) => {
            bevy::log::warn!("Couldn't check Android local-network permission: {e}");
            true
        }
    }
}

/// Ask Android to show the runtime `ACCESS_LOCAL_NETWORK` permission dialog on
/// Android 17+ when targeting SDK 37+. Runs on the Java UI thread.
pub fn request_local_network_permission() {
    if AndroidApp::sdk_version() < 37 {
        return;
    }
    let Some(app) = ANDROID_APP.get() else {
        return;
    };
    let app_ui = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        // Safety: the process's JavaVM, which lives as long as the process.
        let vm = unsafe { jni::JavaVM::from_raw(app_ui.vm_as_ptr().cast()) };
        let res = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let raw = app_ui.activity_as_ptr() as jni::sys::jobject;
            // Safety: a global reference to the activity, which `app` keeps.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            if app_target_sdk(env, &activity)?.is_some_and(|sdk| sdk < 37) {
                return Ok(());
            }
            let perm = env.new_string(ACCESS_LOCAL_NETWORK)?;
            let status = env
                .call_method(
                    &activity,
                    jni_str!("checkSelfPermission"),
                    jni_sig!((permission: java.lang.String) -> int),
                    &[JValue::Object(&perm)],
                )?
                .i()?;
            if status == PERMISSION_GRANTED {
                return Ok(());
            }
            let string_cls = env.find_class(jni_str!("java/lang/String"))?;
            let perms = env.new_object_array(1, string_cls, &perm)?;
            env.call_method(
                &activity,
                jni_str!("requestPermissions"),
                jni_sig!("([Ljava/lang/String;I)V"),
                &[
                    JValue::Object(&perms),
                    JValue::Int(LOCAL_NETWORK_PERMISSION_REQUEST_CODE),
                ],
            )?;
            Ok(())
        });
        if let Err(e) = res {
            bevy::log::warn!("Couldn't request Android local-network permission: {e}");
        }
    }));
}

/// Out of a window into fullscreen, or back to that window: what winit's
/// fullscreen calls do elsewhere, but not on Android. The system answers
/// later, and ignores what it can't do: on a phone, where there's no window
/// to go back to, nothing happens.
pub fn toggle_fullscreen() -> Result<(), String> {
    // Activity.requestFullscreenMode came with Android 14.
    if AndroidApp::sdk_version() < 34 {
        return Err("it needs Android 14 or later".into());
    }
    let app = ANDROID_APP.get().ok_or("there's no activity yet")?;
    // Safety: the process's JavaVM, which lives as long as the process.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        // Safety: a global reference to the activity, which `app` keeps.
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        flip_fullscreen(env, &activity)
    })
    .map_err(|e| e.to_string())
}

/// Asks for whichever of the two the activity isn't in now. The system can
/// also change it, from the window's own controls, so it's asked each time.
fn flip_fullscreen(env: &mut Env, activity: &JObject) -> jni::errors::Result<()> {
    // Activity.FULLSCREEN_MODE_REQUEST_EXIT and _ENTER.
    const EXIT: i32 = 0;
    const ENTER: i32 = 1;
    let windowed = env
        .call_method(
            activity,
            jni_str!("isInMultiWindowMode"),
            jni_sig!(() -> bool),
            &[],
        )?
        .z()?;
    env.call_method(
        activity,
        jni_str!("requestFullscreenMode"),
        jni_sig!((request: int, callback: android.os.OutcomeReceiver) -> void),
        &[
            JValue::Int(if windowed { ENTER } else { EXIT }),
            JValue::Object(&JObject::null()),
        ],
    )?;
    Ok(())
}

/// Match the system bars (status bar, navigation bar, desktop dock/taskbar) to
/// whether the activity is currently fullscreen. Runs on the Java UI thread so
/// window/view methods don't throw `CalledFromWrongThreadException`.
pub fn sync_system_bars() {
    let Some(app) = ANDROID_APP.get() else {
        return;
    };
    let app_ui = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        // Safety: the process's JavaVM, which lives as long as the process.
        let vm = unsafe { jni::JavaVM::from_raw(app_ui.vm_as_ptr().cast()) };
        let res = vm.attach_current_thread(|env| {
            let raw = app_ui.activity_as_ptr() as jni::sys::jobject;
            // Safety: a global reference to the activity, which `app` keeps.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            let windowed = env
                .call_method(
                    &activity,
                    jni_str!("isInMultiWindowMode"),
                    jni_sig!(() -> bool),
                    &[],
                )?
                .z()?;
            apply_system_bars(env, &activity, !windowed)
        });
        if let Err(e) = res {
            bevy::log::warn!("Couldn't update Android system bars: {e}");
        }
    }));
}

/// Hide system bars (including desktop taskbar/dock) when fullscreen, and
/// restore them when in a desktop window so the caption bar inset stays intact.
fn apply_system_bars(
    env: &mut Env,
    activity: &JObject,
    fullscreen: bool,
) -> jni::errors::Result<()> {
    let window = env
        .call_method(
            activity,
            jni_str!("getWindow"),
            jni_sig!(() -> android.view.Window),
            &[],
        )?
        .l()?;
    if window.is_null() {
        return Ok(());
    }
    if AndroidApp::sdk_version() >= 30 {
        env.call_method(
            &window,
            jni_str!("setDecorFitsSystemWindows"),
            jni_sig!((decorFitsSystemWindows: bool) -> void),
            &[JValue::Bool(!fullscreen)],
        )?;
        // WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT / _ALWAYS.
        const CUTOUT_DEFAULT: i32 = 0;
        const CUTOUT_ALWAYS: i32 = 3;
        let attrs = env
            .call_method(
                &window,
                jni_str!("getAttributes"),
                jni_sig!(() -> android.view.WindowManager::LayoutParams),
                &[],
            )?
            .l()?;
        if !attrs.is_null() {
            env.set_field(
                &attrs,
                jni_str!("layoutInDisplayCutoutMode"),
                jni_sig!(int),
                JValue::Int(if fullscreen {
                    CUTOUT_ALWAYS
                } else {
                    CUTOUT_DEFAULT
                }),
            )?;
            env.call_method(
                &window,
                jni_str!("setAttributes"),
                jni_sig!((a: android.view.WindowManager::LayoutParams) -> void),
                &[JValue::Object(&attrs)],
            )?;
        }
        // Ensure DecorView is installed before asking for its insets controller.
        let _ = env.call_method(
            &window,
            jni_str!("getDecorView"),
            jni_sig!(() -> android.view.View),
            &[],
        )?;
        let controller = env
            .call_method(
                &window,
                jni_str!("getInsetsController"),
                jni_sig!(() -> android.view.WindowInsetsController),
                &[],
            )?
            .l()?;
        if controller.is_null() {
            return Ok(());
        }
        let bars = env
            .call_static_method(
                jni_str!("android/view/WindowInsets$Type"),
                jni_str!("systemBars"),
                jni_sig!(() -> int),
                &[],
            )?
            .i()?;
        if fullscreen {
            // WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE.
            const TRANSIENT_BY_SWIPE: i32 = 2;
            env.call_method(
                &controller,
                jni_str!("setSystemBarsBehavior"),
                jni_sig!((behavior: int) -> void),
                &[JValue::Int(TRANSIENT_BY_SWIPE)],
            )?;
            env.call_method(
                &controller,
                jni_str!("hide"),
                jni_sig!((types: int) -> void),
                &[JValue::Int(bars)],
            )?;
        } else {
            env.call_method(
                &controller,
                jni_str!("show"),
                jni_sig!((types: int) -> void),
                &[JValue::Int(bars)],
            )?;
        }
    } else {
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!(() -> android.view.View),
                &[],
            )?
            .l()?;
        if !decor.is_null() {
            // IMMERSIVE_STICKY | FULLSCREEN | HIDE_NAVIGATION
            // | LAYOUT_STABLE | LAYOUT_FULLSCREEN | LAYOUT_HIDE_NAVIGATION.
            const IMMERSIVE: i32 = 0x1000 | 0x0004 | 0x0002 | 0x0100 | 0x0400 | 0x0200;
            env.call_method(
                &decor,
                jni_str!("setSystemUiVisibility"),
                jni_sig!((visibility: int) -> void),
                &[JValue::Int(if fullscreen { IMMERSIVE } else { 0 })],
            )?;
        }
    }
    Ok(())
}

/// Whether Android is finishing this activity (e.g. window close button or
/// taskbar close), as opposed to merely pausing or backgrounding it.
pub fn is_finishing() -> bool {
    let Some(app) = ANDROID_APP.get() else {
        return false;
    };
    // Safety: the process's JavaVM, which lives as long as the process.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        // Safety: a global reference to the activity, which `app` keeps.
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        env.call_method(
            &activity,
            jni_str!("isFinishing"),
            jni_sig!(() -> bool),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Removes the Android task from desktop taskbars/Recents and terminates the
/// process when dropped (both on normal exit and if `client::run` panics or
/// returns [`AppExit::Error`]).
///
/// Simply returning from `android_main` (or unwinding into `android-activity`'s
/// `catch_unwind`) calls `Activity.finish()`, leaving a dead task in desktop
/// taskbars and keeping the process frozen in Android's cache. On relaunch,
/// Android unfreezes that process where Bevy's `ANDROID_APP` (`OnceLock`) still
/// holds the destroyed first activity and `winit` panics trying to create a
/// second `EventLoop`, trapping the app in a relaunch crash loop.
///
/// On fatal failures, this sets bionic's abort message and calls `abort()`
/// after removing the task so `debuggerd` preserves the exact panic or
/// `RenderError` in `LOG_ID_CRASH` and a native tombstone.
#[derive(Default)]
pub struct ExitGuard {
    exit_error: bool,
}

impl ExitGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_exit(&mut self, exit: AppExit) {
        if exit.is_error() {
            self.exit_error = true;
        }
    }
}

impl Drop for ExitGuard {
    fn drop(&mut self) {
        let failed = std::thread::panicking() || self.exit_error;
        if failed {
            let msg = FIRST_FATAL.get().map(String::as_str).unwrap_or_else(|| {
                let fallback = if std::thread::panicking() {
                    "panic on android_main"
                } else {
                    "Bevy exited with AppExit::Error"
                };
                record_fatal(fallback);
                fallback
            });
            let c_msg = sanitize_for_c(msg);
            // Safety: c_msg is NUL-terminated; bionic copies it immediately so
            // debuggerd writes it into LOG_ID_CRASH and the native tombstone.
            unsafe {
                android_set_abort_message(c_msg.as_ptr());
            }
            finish_and_remove_task();
            std::process::abort();
        }
        finish_and_remove_task();
        std::process::exit(0);
    }
}

fn finish_and_remove_task() {
    if let Some(app) = ANDROID_APP.get() {
        // Safety: the process's JavaVM, which lives as long as the process.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
        let res = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            // Safety: a global reference to the activity, which `app` keeps.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            // Call directly rather than via run_on_java_main_thread: when the
            // OS closes the window, onDestroy waits on the Java main thread
            // for android_main to return.
            env.call_method(
                &activity,
                jni_str!("finishAndRemoveTask"),
                jni_sig!(() -> void),
                &[],
            )?;
            Ok(())
        });
        if let Err(e) = res {
            bevy::log::warn!("Couldn't remove the Android task: {e}");
        }
    }
}
