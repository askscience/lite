//! What the app calls: the engine of `lite-phone-link`, spoken to in JSON, and the
//! reader of QR codes. The Kotlin side is `Link.kt`. The windows of Lite's apps are in
//! `window.rs`; what they keep, made one with the computer's, in `same.rs`.
#![cfg(target_os = "android")]

mod same;
mod window;

use std::path::PathBuf;
use std::sync::Mutex;

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jint, jstring};
use jni::{JNIEnv, JavaVM};
use lite_phone_link::{way, Engine, News, SCHEME};

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn tell(vm: &JavaVM, to: &GlobalRef, n: &News) {
    let Ok(mut env) = vm.attach_current_thread() else { return };
    let Ok(json) = serde_json::to_string(n) else { return };
    // (Frees the text now: the engine's thread never goes back to Java.)
    let _ = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
        let s = env.new_string(json)?;
        env.call_method(to, "news", "(Ljava/lang/String;)V", &[JValue::Object(&s)])?;
        Ok(())
    });
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
}

/// `context` is the application's: it lives as long as the process.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_start(mut env: JNIEnv, _: JClass, context: JObject, file: JString, inbox: JString, name: JString, listener: JObject) {
    let mut engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if engine.is_some() {
        return;
    }
    let (Ok(vm), Ok(context), Ok(listener)) = (env.get_java_vm(), env.new_global_ref(&context), env.new_global_ref(&listener)) else { return };
    // SAFETY: the VM outlives the process' code, and the reference is never freed.
    unsafe { iroh::dns::install_android_jni_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()) };
    std::mem::forget(context);
    let (file, inbox, name) = (text(&mut env, &file), text(&mut env, &inbox), text(&mut env, &name));
    *engine = Some(Engine::start(PathBuf::from(file), PathBuf::from(inbox), name, way(), move |n| tell(&vm, &listener, &n)));
}

#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_ask(mut env: JNIEnv, _: JClass, json: JString) {
    let json = text(&mut env, &json);
    if let (Some(e), Ok(a)) = (&*ENGINE.lock().unwrap_or_else(|e| e.into_inner()), serde_json::from_str(&json)) {
        e.ask(a);
    }
}

/// The code of a computer in a picture of the camera (its brightness, `stride` bytes a
/// row), or null.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_scan(env: JNIEnv, _: JClass, light: JByteArray, w: jint, h: jint, stride: jint) -> jstring {
    let none = std::ptr::null_mut();
    let Ok(b) = env.convert_byte_array(&light) else { return none };
    let (Ok(w), Ok(h), Ok(stride)) = (usize::try_from(w), usize::try_from(h), usize::try_from(stride)) else { return none };
    if w == 0 || h == 0 || stride < w || stride.checked_mul(h - 1).and_then(|n| n.checked_add(w)).is_none_or(|n| n > b.len()) {
        return none;
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| b[y * stride + x]);
    let found = img.detect_grids().into_iter().filter_map(|g| g.decode().ok()).map(|(_, t)| t).find(|t| t.starts_with(SCHEME));
    found.and_then(|t| env.new_string(t).ok()).map_or(none, JString::into_raw)
}
