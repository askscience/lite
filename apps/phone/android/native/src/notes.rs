//! The notes of this phone, for the computer (lite_notes_core::sync::Far).

use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use lite_compat::db::Db;
use lite_notes_core::sync::Far;
use lite_notes_core::{store, MIGRATIONS};

const USER: &str = "local";

struct Here {
    db: Db,
    far: Far,
    /// Changes when the app writes in it.
    version: i64,
}

static HERE: Mutex<Option<Here>> = Mutex::new(None);

fn version(db: &Db) -> i64 {
    db.query("PRAGMA data_version", &[]).ok().and_then(|r| r.first().map(|r| lite_compat::util::as_int(&r[0]))).unwrap_or(0)
}

/// Runs `f` on the notes of the app's `files`, made when there are none yet.
fn with<T>(files: &str, f: impl FnOnce(&mut Here) -> Option<T>) -> Option<T> {
    let mut here = HERE.lock().unwrap_or_else(|e| e.into_inner());
    if here.is_none() {
        let dir = Path::new(files).join("home/.local/share/lite/notes");
        std::fs::create_dir_all(&dir).ok()?;
        let db = Db::open_file(&dir.join("notes.db")).ok()?;
        db.migrate(MIGRATIONS).ok()?;
        *here = Some(Here { version: version(&db), db, far: Far::default() });
    }
    f(here.as_mut()?)
}

/// The answer to what the computer says, or null. `touched` in it: notes changed here.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_notes(mut env: JNIEnv, _: JClass, files: JString, json: JString) -> jstring {
    let (files, json) = (crate::text(&mut env, &files), crate::text(&mut env, &json));
    let said = serde_json::from_str(&json).ok().and_then(|v| with(&files, |h| h.far.hear(&h.db, USER, &v).ok()));
    let Some((Some(mut answer), touched)) = said else { return std::ptr::null_mut() };
    if touched {
        answer["touched"] = true.into();
        // The app that shows them, when it is open.
        if let Ok(s) = UnixDatagram::unbound() {
            let _ = s.send_to(b"refresh", Path::new(&files).join("run/lite/lite-notes.sock"));
        }
    }
    env.new_string(answer.to_string()).map_or(std::ptr::null_mut(), JString::into_raw)
}

/// Whether the app wrote notes since the last look.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_notesWritten(mut env: JNIEnv, _: JClass, files: JString) -> jboolean {
    let files = crate::text(&mut env, &files);
    with(&files, |h| {
        let v = version(&h.db);
        Some(v != std::mem::replace(&mut h.version, v))
    })
    .unwrap_or(false)
    .into()
}

/// The notes that come first, for the widgets: `[{title, body}]`.
#[no_mangle]
pub extern "system" fn Java_eu_liteaura_phone_Native_firstNotes(mut env: JNIEnv, _: JClass, files: JString, many: jint) -> jstring {
    let files = crate::text(&mut env, &files);
    let all = with(&files, |h| {
        let q = store::ListQuery { limit: Some(many.into()), ..Default::default() };
        let all = store::list(&h.db, USER, &q).ok()?;
        Some(all.into_iter().map(|n| serde_json::json!({"title": n.note.display_title(), "body": n.note.body.chars().take(600).collect::<String>()})).collect::<serde_json::Value>())
    });
    all.and_then(|v| env.new_string(v.to_string()).ok()).map_or(std::ptr::null_mut(), JString::into_raw)
}
