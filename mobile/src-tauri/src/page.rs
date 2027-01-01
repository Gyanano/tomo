//! What the page can ask for. All of it goes through one command, so that a browser on the computer
//! can show the same page (`examples/browser.rs`).

use std::sync::Arc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::link::Link;

/// A request of the page.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Wish {
    /// What changed after `since`; waits for it.
    Wait { since: u64 },
    Dial { computer: String, bot: String, session: String },
    Listen { session: String },
    Speak { session: String, text: Option<String>, audio: Option<String> },
    HangUp { session: String },
    Pair { code: String },
    Unpair { computer: String },
    Ask { computer: String, method: String, path: String, #[serde(default)] body: Value },
    /// Sends a file. `content` is Base64.
    Upload { computer: String, name: String, kind: String, content: String },
    /// `keep` is set for files that never change.
    File { computer: String, path: String, #[serde(default)] keep: bool },
    /// Whether somebody looks at the page.
    Wake { awake: bool },
    /// How the owner calls this phone.
    Name { name: String },
}

pub async fn grant(link: &Link, wish: Wish) -> Result<Value, String> {
    Ok(match wish {
        Wish::Wait { since } => link.wait(since).await,
        Wish::Dial { computer, bot, session } => json!(link.dial(computer, bot, session).await?),
        Wish::Listen { session } => link.listen(&session).await?,
        Wish::Speak { session, text, audio } => json!(link.speak(&session, text, audio)?),
        Wish::HangUp { session } => json!(link.hang_up(&session)),
        Wish::Pair { code } => json!(link.pair(&code).await?),
        Wish::Unpair { computer } => json!(link.unpair(&computer).await?),
        Wish::Ask { computer, method, path, body } => json!(link.ask(&computer, &method, &path, body).await?),
        Wish::Upload { computer, name, kind, content } => {
            let bytes = base64::engine::general_purpose::STANDARD.decode(content).map_err(|_| "unreadable")?;
            link.upload(&computer, &name, &kind, bytes).await?
        }
        Wish::File { computer, path, keep } => json!(link.file(&computer, &path, keep).await?),
        Wish::Wake { awake } => {
            link.wake(awake);
            Value::Null
        }
        Wish::Name { name } => {
            link.call_me(&name);
            Value::Null
        }
    })
}

#[tauri::command]
async fn tomo(link: tauri::State<'_, Arc<Link>>, wish: Wish) -> Result<Value, String> {
    let link = link.inner().clone();
    grant(&link, wish).await
}

/// Asks the phone itself: whether it lets the app ring, or what a notification led to.
#[tauri::command]
async fn phone(app: tauri::AppHandle, wish: String) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let system = app.state::<crate::android::System>().0.clone();
        let asked = system.run_mobile_plugin_async::<Value>("ask", json!({ "wish": wish })).await;
        return asked.map_err(|e| e.to_string());
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, wish);
        Ok(Value::Null)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default();
    #[cfg(mobile)]
    let app = app.plugin(tauri_plugin_barcode_scanner::init()).plugin(tauri_plugin_biometric::init());
    #[cfg(target_os = "android")]
    let app = app.plugin(crate::android::system());
    app.invoke_handler(tauri::generate_handler![tomo, phone])
        .setup(|app| {
            use tauri::Manager;
            let link = Link::open(&app.path().app_data_dir()?, true);
            app.manage(link.clone());
            tauri::async_runtime::spawn(link.run(|_, _| ()));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the app did not start");
}
