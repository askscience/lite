//! What Lite's apps keep on this phone, for the computer and for the widgets (lite-phone-same).

use std::collections::BTreeMap;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use lite_phone_same::{first, Answer, Book, APPS};

struct Here {
    book: Book,
    answer: Answer,
}

static HERE: Mutex<BTreeMap<&'static str, Here>> = Mutex::new(BTreeMap::new());

/// Runs `f` on the rows of an app of `files`, made when there are none yet.
fn with<T>(files: &str, app: &str, f: impl FnOnce(&mut Here) -> Option<T>) -> Option<T> {
    let app = APPS.into_iter().find(|a| *a == app)?;
    let mut here = HERE.lock().unwrap_or_else(|e| e.into_inner());
    if !here.contains_key(app) {
        let book = Book::open(&Path::new(files).join("home/.local/share/lite"), app).ok()?;
        here.insert(app, Here { book, answer: Answer::new(app) });
    }
    f(here.get_mut(app)?)
}

fn give(env: &JNIEnv, s: Option<String>) -> jstring {
    s.and_then(|s| env.new_string(s).ok()).map_or(std::ptr::null_mut(), JString::into_raw)
}

#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_apps(env: JNIEnv, _: JClass) -> jstring {
    give(&env, Some(APPS.join(" ")))
}

/// The answer to what the computer says, or null. `touched` in it: something changed here.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_same(mut env: JNIEnv, _: JClass, files: JString, app: JString, json: JString) -> jstring {
    let (files, app, json) = (crate::text(&mut env, &files), crate::text(&mut env, &app), crate::text(&mut env, &json));
    let said = serde_json::from_str(&json).ok().and_then(|v| with(&files, &app, |h| h.answer.hear(&h.book.db, &v).ok()));
    let Some((Some(mut answer), touched)) = said else { return std::ptr::null_mut() };
    if touched {
        answer["touched"] = true.into();
        // The app that shows it, when it is open.
        if let Ok(s) = UnixDatagram::unbound() {
            let _ = s.send_to(b"refresh", Path::new(&files).join(format!("run/lite/lite-{app}.sock")));
        }
    }
    give(&env, Some(answer.to_string()))
}

/// The apps that wrote something since the last look, with a space between them.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_written(mut env: JNIEnv, _: JClass, files: JString) -> jstring {
    let files = crate::text(&mut env, &files);
    let all: Vec<_> = APPS.into_iter().filter(|a| with(&files, a, |h| Some(h.book.written())) == Some(true)).collect();
    give(&env, Some(all.join(" ")))
}

/// What a widget of the app shows first (JSON).
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_first(mut env: JNIEnv, _: JClass, files: JString, app: JString, many: jint) -> jstring {
    let (files, app) = (crate::text(&mut env, &files), crate::text(&mut env, &app));
    let v = with(&files, &app, |h| first(&h.book.db, &app, many.max(0) as usize).ok());
    give(&env, v.map(|v| v.to_string()))
}
