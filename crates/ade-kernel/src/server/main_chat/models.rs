//! The models that each engine offers, asked from the engine itself and kept for a while.

use ade_harness::{list_api_models, list_cli_models, ModelInfo, ModelQuery};

use super::*;

const FILE: &str = "models.json";
/// Engines get new models now and then, and asking takes some seconds.
const FRESH_MS: u64 = 12 * 3_600_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Known {
    at_ms: u64,
    /// Program or address that was asked. A change makes the list old.
    source: String,
    models: Vec<ModelInfo>,
}

type Catalog = BTreeMap<String, Known>;

fn folder(pool: &RepoPool) -> PathBuf {
    pool.settings_path.parent().unwrap_or(FsPath::new(".")).to_path_buf()
}

fn read(pool: &RepoPool) -> Catalog {
    let raw = std::fs::read(folder(pool).join(FILE)).unwrap_or_default();
    serde_json::from_slice(&raw).unwrap_or_default()
}

/// One question at a time for each engine, so that two windows do not start it twice.
async fn turn_of(driver: &str) -> tokio::sync::OwnedMutexGuard<()> {
    static ALL: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, Arc<Mutex<()>>>>> = std::sync::OnceLock::new();
    let lock = {
        let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        all.entry(driver.to_string()).or_default().clone()
    };
    lock.lock_owned().await
}

fn source_of(settings: &UserSettings, driver: &str) -> String {
    match ApiVendor::from_driver_id(driver) {
        Some(vendor) => {
            // The key decides which models there are. Its digest is enough to notice a new one.
            let key = settings.resolve_api_key(vendor).map(|(_, key)| key).unwrap_or_default();
            let digest = hex::encode(&Sha256::digest(key.as_bytes())[..6]);
            format!("{} {digest}", settings.api_providers.get(vendor).base_url.trim())
        }
        None => driver_overrides_from_settings(settings, driver).0.unwrap_or_default(),
    }
}

async fn ask(settings: &UserSettings, driver: &str) -> Result<Vec<ModelInfo>, String> {
    if let Some(vendor) = ApiVendor::from_driver_id(driver) {
        let (_, api_key) = settings.resolve_api_key(vendor).ok_or("no API key")?;
        return list_api_models(&ApiTurnConfig {
            vendor,
            api_key,
            base_url: settings.api_providers.get(vendor).base_url.clone(),
            model: String::new(),
            reasoning_effort: String::new(),
            system_prompt: None,
            proxy_env_overrides: settings.proxy_env_overrides(),
            auto_system_proxy: settings.auto_system_proxy,
            enable_tools: false,
            max_tool_steps: 1,
            mcp_servers: Vec::new(),
            kernel_bridge: None,
            readable_paths: Vec::new(),
            driver_instance_id_override: None,
        })
        .await;
    }
    let (binary, _, proxy, proxy_env_overrides) = driver_overrides_from_settings(settings, driver);
    let empty = tempfile::tempdir().map_err(|e| e.to_string())?;
    list_cli_models(&ModelQuery {
        driver,
        binary_override: binary.as_deref(),
        work_dir: empty.path(),
        auto_system_proxy: proxy.unwrap_or(true),
        proxy_env_overrides,
    })
    .await
}

/// The lists that are known already. Starts no engine.
pub(crate) async fn known_models(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let settings = pool.settings.read().await.clone();
    let mut known = read(&pool);
    known.retain(|driver, k| k.source == source_of(&settings, driver));
    let lists: BTreeMap<String, Vec<ModelInfo>> = known.into_iter().map(|(d, k)| (d, k.models)).collect();
    Ok(Json(serde_json::json!({ "engines": lists })))
}

#[derive(Deserialize)]
pub(crate) struct ModelsQuery {
    #[serde(default)]
    refresh: bool,
}

/// `{ models, at_ms, error }`. After a failure the older list comes with the error.
pub(crate) async fn engine_models(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(driver): Path<String>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    if driver == "mock" || !crate::settings::is_bot_driver(&driver) {
        return Err((StatusCode::NOT_FOUND, "unknown engine".to_string()));
    }
    let asked_ms = now_ms();
    let _turn = turn_of(&driver).await;
    let settings = pool.settings.read().await.clone();
    let source = source_of(&settings, &driver);
    let known = read(&pool).remove(&driver).filter(|k| k.source == source);
    // Whoever waited here takes the answer that came meanwhile.
    let fresh = |k: &&Known| {
        let old = now_ms().saturating_sub(k.at_ms) > FRESH_MS;
        !old && (!query.refresh || k.at_ms >= asked_ms)
    };
    if let Some(k) = known.as_ref().filter(fresh) {
        return Ok(Json(serde_json::json!({ "models": k.models, "at_ms": k.at_ms })));
    }
    match ask(&settings, &driver).await {
        Ok(models) => {
            let new = Known { at_ms: now_ms(), source, models };
            let answer = serde_json::json!({ "models": new.models, "at_ms": new.at_ms });
            static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = read(&pool);
            all.insert(driver, new);
            let saved = serde_json::to_vec_pretty(&all)
                .map_err(|e| e.to_string())
                .and_then(|raw| crate::memory::write_regular_atomic(&folder(&pool), FILE, &raw));
            if let Err(e) = saved {
                tracing::warn!(error = %e, "cannot save the lists of models");
            }
            Ok(Json(answer))
        }
        Err(error) => {
            tracing::info!(%driver, %error, "the engine gave no list of models");
            let (models, at_ms) = known.map_or((Vec::new(), None), |k| (k.models, Some(k.at_ms)));
            Ok(Json(serde_json::json!({ "models": models, "at_ms": at_ms, "error": error })))
        }
    }
}
