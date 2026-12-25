//! JNI entry points for `se.ferrite.browser.sync.Native`. As in `jni_api`, every
//! entry point catches panics. Strings are JSON.
//!
//! The handle is a leaked `Box<Sync>` that lives as long as the process: the
//! application opens one and never frees it.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use anyhow::{anyhow, Result};
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jlong, jstring};
use jni::{JNIEnv, JavaVM};

use crate::sync::{phone_options, Callbacks, Sync};

/// The Kotlin `HostCallbacks` object.
struct KotlinHost {
    vm: JavaVM,
    object: GlobalRef,
}

impl KotlinHost {
    /// Call a method taking strings and returning a string or nothing. An
    /// exception is logged, cleared and returned as an error.
    fn invoke(&self, name: &str, arg: Option<&str>, returns: bool) -> Result<Option<String>> {
        // Engine threads stay attached until they end.
        let mut env = self.vm.attach_current_thread_permanently()?;
        // Attached threads never return to Java: local references must be freed here.
        let result: jni::errors::Result<Option<String>> = env.with_local_frame(16, |env| {
            let arg = arg.map(|a| env.new_string(a)).transpose()?;
            let signature = match (&arg, returns) {
                (None, _) => "()Ljava/lang/String;",
                (Some(_), true) => "(Ljava/lang/String;)Ljava/lang/String;",
                (Some(_), false) => "(Ljava/lang/String;)V",
            };
            let value = match &arg {
                Some(a) => env.call_method(&self.object, name, signature, &[JValue::Object(a)])?,
                None => env.call_method(&self.object, name, signature, &[])?,
            };
            if !returns {
                return Ok(None);
            }
            let object = value.l()?;
            if object.is_null() {
                return Ok(None);
            }
            Ok(Some(env.get_string(&JString::from(object))?.into()))
        });
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
            return Err(anyhow!("{name} threw an exception"));
        }
        result.map_err(|e| anyhow!("{name}: {e}"))
    }

    fn string(&self, name: &str, arg: Option<&str>) -> Result<String> {
        self.invoke(name, arg, true)?
            .ok_or_else(|| anyhow!("{name} returned nothing"))
    }
}

impl Callbacks for KotlinHost {
    fn instance(&self) -> Result<String> {
        self.string("instance", None)
    }

    fn local(&self, want: &str) -> Result<String> {
        self.string("local", Some(want))
    }

    fn apply(&self, changes: &str) -> Result<()> {
        self.invoke("apply", Some(changes), false).map(drop)
    }

    fn received(&self, pages: &str) {
        // Already logged by `invoke`.
        let _ = self.invoke("received", Some(pages), false);
    }

    fn status(&self, status: &str) {
        let _ = self.invoke("status", Some(status), false);
    }
}

fn string(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

fn open(env: &mut JNIEnv, dir: &JString, name: &JString, callbacks: &JObject) -> Option<Sync> {
    let dir = string(env, dir)?;
    let name = string(env, name)?;
    let host = KotlinHost {
        vm: env.get_java_vm().ok()?,
        object: env.new_global_ref(callbacks).ok()?,
    };
    Sync::open(Path::new(&dir), &name, Box::new(host), phone_options()).ok()
}

/// Returns 0 if the engine cannot be opened.
#[no_mangle]
pub extern "system" fn Java_se_ferrite_browser_sync_Native_open(
    mut env: JNIEnv,
    _class: JClass,
    dir: JString,
    name: JString,
    callbacks: JObject,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        open(&mut env, &dir, &name, &callbacks)
            .map(|s| Box::into_raw(Box::new(s)) as jlong)
            .unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// `{"ok": ..}` or `{"error": ..}`; null only if even that could not be made.
#[no_mangle]
pub extern "system" fn Java_se_ferrite_browser_sync_Native_call(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    method: JString,
    args: JString,
) -> jstring {
    let answer = catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return None;
        }
        // SAFETY: the handle came from `open` and is never freed.
        let sync = unsafe { &*(handle as *const Sync) };
        let method = string(&mut env, &method)?;
        let args = string(&mut env, &args)?;
        Some(sync.call(&method, &args))
    }))
    .unwrap_or(None);
    match answer.and_then(|s| env.new_string(s).ok()) {
        Some(s) => s.into_raw(),
        None => std::ptr::null_mut(),
    }
}
