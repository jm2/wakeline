// SPDX-License-Identifier: GPL-3.0-or-later
//! What the game needs from Android's Java side, called through JNI. The
//! app has no Java code of its own (NativeActivity), so the calls go to
//! the platform's classes directly.

use jni::objects::{Global, JObject};
use jni::{JValue, jni_sig, jni_str};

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
