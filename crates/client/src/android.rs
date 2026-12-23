// SPDX-License-Identifier: GPL-3.0-or-later
//! What the game needs from Android's Java side, called through JNI. The
//! app has no Java code of its own (NativeActivity), so the calls go to
//! the platform's classes directly.

use bevy::android::{ANDROID_APP, android_activity::AndroidApp};
use jni::objects::{Global, JObject};
use jni::{Env, JValue, jni_sig, jni_str};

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

/// Removes the Android task from desktop taskbars/Recents and exits the process
/// when dropped (both on normal exit and if `client::run` unwinds on panic).
///
/// Simply returning from `android_main` (or unwinding into `android-activity`'s
/// `catch_unwind`) calls `Activity.finish()`, leaving a dead task in desktop
/// taskbars and keeping the process frozen in Android's cache. On relaunch,
/// Android unfreezes that process where Bevy's `ANDROID_APP` (`OnceLock`) still
/// holds the destroyed first activity and `winit` panics trying to create a
/// second `EventLoop`, trapping the app in a relaunch crash loop.
pub struct ExitGuard;

impl Drop for ExitGuard {
    fn drop(&mut self) {
        finish_and_exit(if std::thread::panicking() { 1 } else { 0 });
    }
}

fn finish_and_exit(code: i32) -> ! {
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
    std::process::exit(code);
}
