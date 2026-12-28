//! The windows of Lite's apps ([`lite_phone_shell`]) on Android `Surface`s. The Kotlin
//! side is `Window.kt`, which holds a window by its address, from `open` to `close`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard};

use jni::objects::{JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jfloat, jint, jlong, jobjectArray};
use jni::JNIEnv;
use lite_phone_shell::{Do, News, Screen, Shell};

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// `ANativeWindow_Buffer`.
#[repr(C)]
struct Buffer {
    w: i32,
    h: i32,
    /// In pixels.
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

const RGBA_8888: i32 = 1;

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject) -> *mut c_void;
    fn ANativeWindow_release(w: *mut c_void);
    fn ANativeWindow_setBuffersGeometry(w: *mut c_void, width: i32, height: i32, format: i32) -> i32;
    fn ANativeWindow_lock(w: *mut c_void, out: *mut Buffer, dirty: *mut Rect) -> i32;
    fn ANativeWindow_unlockAndPost(w: *mut c_void) -> i32;
}

/// A Surface, let go of when dropped.
struct Pane {
    w: NonNull<c_void>,
    size: (u32, u32),
}

// SAFETY: an ANativeWindow is counted and may be used from any thread; the Mutex around
// it lets one at a time.
unsafe impl Send for Pane {}

impl Drop for Pane {
    fn drop(&mut self) {
        // SAFETY: from `ANativeWindow_fromSurface`, released once.
        unsafe { ANativeWindow_release(self.w.as_ptr()) }
    }
}

type Glass = Arc<Mutex<Option<Pane>>>;

fn lock(g: &Glass) -> MutexGuard<'_, Option<Pane>> {
    g.lock().unwrap_or_else(|e| e.into_inner())
}

struct OnGlass(Glass);

impl Screen for OnGlass {
    fn show(&mut self, px: &[u8], stride: usize, w: u32, h: u32, part: (u32, u32, u32, u32)) -> bool {
        let mut g = lock(&self.0);
        let Some(p) = g.as_mut() else { return false };
        let mut b = Buffer { w: 0, h: 0, stride: 0, format: 0, bits: std::ptr::null_mut(), reserved: [0; 6] };
        // Android widens it to what the buffer it gives lacks.
        let mut d = Rect { left: part.0 as i32, top: part.1 as i32, right: (part.0 + part.2) as i32, bottom: (part.1 + part.3) as i32 };
        // SAFETY: the window is alive while `g` is held, and the two are written by it.
        unsafe {
            if p.size != (w, h) {
                if ANativeWindow_setBuffersGeometry(p.w.as_ptr(), w as i32, h as i32, RGBA_8888) != 0 {
                    return false;
                }
                p.size = (w, h);
                d = Rect { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            }
            if ANativeWindow_lock(p.w.as_ptr(), &mut b, &mut d) != 0 {
                return false;
            }
        }
        let (bw, bh) = (b.w.clamp(0, w as i32), b.h.clamp(0, h as i32));
        let (x0, x1) = (d.left.clamp(0, bw) as usize, d.right.clamp(0, bw) as usize);
        let (y0, y1) = (d.top.clamp(0, bh) as usize, d.bottom.clamp(0, bh) as usize);
        if !b.bits.is_null() && b.format == RGBA_8888 && x1 > x0 {
            let n = (x1 - x0) * 4;
            for y in y0..y1 {
                let from = &px[y * stride + x0 * 4..][..n];
                // SAFETY: a locked buffer has `h` rows of `stride` pixels; the rows and
                // columns are cut to its size above.
                unsafe { std::ptr::copy_nonoverlapping(from.as_ptr(), b.bits.cast::<u8>().add((y * b.stride as usize + x0) * 4), n) };
            }
        }
        // SAFETY: locked above.
        unsafe { ANativeWindow_unlockAndPost(p.w.as_ptr()) == 0 }
    }
}

struct Window {
    shell: Shell,
    glass: Glass,
}

/// # Safety
/// `at` is what `open` gave, and `close` was not called for it.
unsafe fn window<'a>(at: jlong) -> Option<&'a Window> {
    // SAFETY: as the caller says.
    unsafe { (at as *const Window).as_ref() }
}

/// A window waiting for an app on the socket `path`, or 0. `listener` hears `news(what,
/// text)` on a thread of its own.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_open(mut env: JNIEnv, _: JClass, path: JString, listener: JObject) -> jlong {
    let path = crate::text(&mut env, &path);
    let (Ok(vm), Ok(to)) = (env.get_java_vm(), env.new_global_ref(&listener)) else { return 0 };
    let glass = Glass::default();
    let news = move |n: News| {
        let (what, text) = match n {
            News::Shown => ("shown", String::new()),
            News::Edges(a, b) => ("edges", format!("#{a:06x} #{b:06x}")),
            News::Write(true) => ("write", String::new()),
            News::Write(false) => ("read", String::new()),
            News::Copied(t) => ("copied", t),
            News::Paste => ("paste", String::new()),
            News::Gone => ("gone", String::new()),
        };
        let Ok(mut env) = vm.attach_current_thread() else { return };
        let _ = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let (what, text) = (env.new_string(what)?, env.new_string(text)?);
            env.call_method(&to, "news", "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&what), JValue::Object(&text)])?;
            Ok(())
        });
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
    };
    match Shell::open(PathBuf::from(path), Box::new(OnGlass(glass.clone())), Box::new(news)) {
        Ok(shell) => Box::into_raw(Box::new(Window { shell, glass })) as jlong,
        Err(e) => {
            eprintln!("lite window: {e}");
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_close(_: JNIEnv, _: JClass, at: jlong) {
    if at != 0 {
        // SAFETY: made by `open`, and Kotlin forgets it with this call.
        drop(unsafe { Box::from_raw(at as *mut Window) });
    }
}

/// `NAME=value` for the app's program.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_env(mut env: JNIEnv, _: JClass, at: jlong, files: JString, assets: JString) -> jobjectArray {
    let none = std::ptr::null_mut();
    let (files, assets) = (crate::text(&mut env, &files), crate::text(&mut env, &assets));
    // SAFETY: Kotlin calls it between `open` and `close`.
    let Some(w) = (unsafe { window(at) }) else { return none };
    let all = w.shell.env(Path::new(&files), Path::new(&assets));
    let make = |env: &mut JNIEnv| -> jni::errors::Result<jobjectArray> {
        let a: JObjectArray = env.new_object_array(all.len() as i32, "java/lang/String", JObject::null())?;
        for (i, (k, v)) in all.iter().enumerate() {
            let s = env.new_string(format!("{k}={}", v.display()))?;
            env.set_object_array_element(&a, i as i32, s)?;
        }
        Ok(a.into_raw())
    };
    make(&mut env).unwrap_or(none)
}

/// The `Surface` to show it on, or null: once this returns nothing touches the old one.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_surface(env: JNIEnv, _: JClass, at: jlong, surface: JObject) {
    // SAFETY: as in `env`.
    let Some(w) = (unsafe { window(at) }) else { return };
    let new = if surface.is_null() {
        None
    } else {
        // SAFETY: a Surface of this call.
        NonNull::new(unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) }).map(|w| Pane { w, size: (0, 0) })
    };
    let there = new.is_some();
    *lock(&w.glass) = new;
    if there {
        w.shell.tell(Do::Repaint);
    }
}

#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_size(_: JNIEnv, _: JClass, at: jlong, width: jint, height: jint, scale: jfloat, hz: jfloat) {
    // SAFETY: as in `env`.
    if let Some(w) = unsafe { window(at) } {
        w.shell.tell(Do::Size { w: width.max(0) as u32, h: height.max(0) as u32, scale, hz });
    }
}

/// `what`: 0 down, 1 moved, 2 up, 3 the system took the fingers.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_finger(_: JNIEnv, _: JClass, at: jlong, what: jint, id: jint, x: jfloat, y: jfloat) {
    // SAFETY: as in `env`.
    if let Some(w) = unsafe { window(at) } {
        w.shell.tell(match what {
            0 => Do::Down { id, x, y },
            1 => Do::Move { id, x, y },
            2 => Do::Up { id },
            _ => Do::Cancel,
        });
    }
}

#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_key(_: JNIEnv, _: JClass, at: jlong, code: jint, ctrl: jboolean, shift: jboolean) {
    // SAFETY: as in `env`.
    if let Some(w) = unsafe { window(at) } {
        w.shell.tell(Do::Key { code: code as u32, ctrl: ctrl != 0, shift: shift != 0 });
    }
}

/// The rest: `text`, `paste` with a text; `clip`, `noclip`, `seen`, `unseen`, `back`, `end`.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Window_tell(mut env: JNIEnv, _: JClass, at: jlong, what: JString, text: JString) {
    let (what, text) = (crate::text(&mut env, &what), crate::text(&mut env, &text));
    // SAFETY: as in `env`.
    let Some(w) = (unsafe { window(at) }) else { return };
    w.shell.tell(match what.as_str() {
        "text" => Do::Text(text),
        "paste" => Do::Paste(text),
        "clip" => Do::Clip(true),
        "noclip" => Do::Clip(false),
        "seen" => Do::Seen(true),
        "unseen" => Do::Seen(false),
        "back" => Do::Back,
        "end" => Do::Close,
        _ => return,
    });
}
