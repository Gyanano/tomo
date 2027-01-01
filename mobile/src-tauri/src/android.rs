//! What only Android has: the service that keeps the link in the background, in a process of its own
//! because the system ends the process of the page when the page is closed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, OnceLock};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jstring};
use jni::JNIEnv;
use serde_json::{json, Value};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};

use crate::link::Link;
use crate::rings::Rings;

static NEWS: OnceLock<Mutex<Receiver<Value>>> = OnceLock::new();
/// The page is on the screen.
static SEEN: AtomicBool = AtomicBool::new(false);

pub struct System(pub PluginHandle<Wry>);

pub fn system() -> TauriPlugin<Wry> {
    Builder::new("system")
        .setup(|app, api| {
            app.manage(System(api.register_android_plugin("dev.tomo.phone", "SystemPlugin")?));
            Ok(())
        })
        .build()
}

fn start(dir: &Path, chinese: bool) {
    let (tx, rx) = channel();
    if NEWS.set(Mutex::new(rx)).is_err() {
        return;
    }
    let link = Link::open(dir, false);
    let rings = Mutex::new(Rings::open(dir, chinese));
    let last = Mutex::new((usize::MAX, 0));
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        runtime.block_on(link.run(move |link, id| {
            let online = link.online();
            if std::mem::replace(&mut *last.lock().unwrap(), online) != online {
                let _ = tx.send(json!({ "kind": "state", "online": online.0, "all": online.1 }));
            }
            let mut rings = rings.lock().unwrap();
            let seen = SEEN.load(Ordering::SeqCst);
            for ring in link.look(id, |scene| rings.look(&scene, seen)).unwrap_or_default() {
                let _ = tx.send(json!(ring));
            }
        }));
    });
}

#[no_mangle]
pub extern "system" fn Java_dev_tomo_phone_Link_start(mut env: JNIEnv, _: JClass, dir: JString, chinese: jboolean) {
    if let Ok(dir) = env.get_string(&dir) {
        start(Path::new(&String::from(dir)), chinese != 0);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_tomo_phone_Link_seen(_: JNIEnv, _: JClass, seen: jboolean) {
    SEEN.store(seen != 0, Ordering::SeqCst);
}

/// Waits for the next news.
#[no_mangle]
pub extern "system" fn Java_dev_tomo_phone_Link_next(env: JNIEnv, _: JClass) -> jstring {
    let line = NEWS.get().and_then(|news| news.lock().unwrap().recv().ok()).map(|v| v.to_string());
    env.new_string(line.unwrap_or_default()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}
