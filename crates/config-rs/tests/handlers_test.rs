// The handlers `config_handlers!` writes, in a small service of its own: a real
// router with the seven routes, the API keys and sessions a reload swaps, and
// the OpenAPI document that names the service's types.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use auth_rs::http::{
    ApiKeyRegistry, AuthMethod, Permission, ResolvedApiKey, SessionKind, SessionStore,
};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use config_rs::keys::{keys_to_apply, swap_keys};
use config_rs::{
    ConfigApiConfig, ConfigErrors, ConfigHost, ConfigMetric, ConfigStore, FsConfigStore, Items,
    Pending, SectionDelta, changed_keys, read_config_yaml,
};
use serde::{Deserialize, Serialize};
use tower::ServiceExt;
use utoipa::{OpenApi, ToSchema};
use web_rs::ApiError;

// ------------------------------------------------------------ a small service

#[derive(Clone, Copy, PartialEq, Debug)]
struct Admin(bool);

impl Permission for Admin {
    fn admin() -> Self {
        Self(true)
    }
}

type AuthContext = auth_rs::http::AuthContext<Admin>;
type ApiKeys = auth_rs::http::ApiKeys<Admin>;

#[derive(Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    port: u16,
    #[serde(default)]
    config_api: ConfigApiConfig,
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Job {
    run: String,
}

#[derive(Clone)]
struct Config {
    settings: Settings,
    jobs: HashMap<String, Job>,
    keys: HashMap<String, serde_json::Value>,
}

const SECTIONS: [&str; 2] = ["jobs", "api_keys"];

fn load(dir: &Path) -> Result<Config, ConfigErrors> {
    let settings = read_config_yaml(dir)?;
    let mut items = Items::read(dir, &SECTIONS, "a-service")?;
    let jobs = items.take("jobs", "job");
    let keys = items.take("api_keys", "API key");
    items.finish()?;
    Ok(Config {
        settings,
        jobs,
        keys,
    })
}

struct AppState {
    store: Arc<dyn ConfigStore<Config = Config>>,
    running: Mutex<Config>,
    sessions: SessionStore<Admin>,
}

#[derive(Serialize, ToSchema)]
struct ConfigSummary {
    jobs: usize,
}

#[derive(Serialize, ToSchema)]
struct ReloadInfo {
    applied: Vec<String>,
    jobs: SectionDelta,
    api_keys: usize,
}

struct Host {
    state: Arc<AppState>,
    keys: ApiKeys,
}

impl ConfigHost<Admin> for Host {
    type Config = Config;
    type Summary = ConfigSummary;
    type Prepared = Vec<ResolvedApiKey<Admin>>;
    type Report = ReloadInfo;

    fn store(&self) -> Option<&Arc<dyn ConfigStore<Config = Config>>> {
        let enabled = self
            .state
            .running
            .lock()
            .unwrap()
            .settings
            .config_api
            .enabled;
        enabled.then_some(&self.state.store)
    }
    fn is_admin(&self, permissions: &Admin) -> bool {
        permissions.0
    }
    fn generation(&self) -> u64 {
        0
    }
    fn summarize(&self, config: &Config) -> ConfigSummary {
        ConfigSummary {
            jobs: config.jobs.len(),
        }
    }
    fn pending(&self, config: &Config) -> Pending {
        let running = self.state.running.lock().unwrap();
        Pending {
            changed: running.jobs != config.jobs,
            restart_required: changed_keys([(
                "port",
                running.settings.port != config.settings.port,
            )]),
        }
    }
    fn prepare(&self, config: &Config) -> Result<Vec<ResolvedApiKey<Admin>>, ApiError> {
        let resolved = config.keys.keys().map(|id| match id.as_str() {
            "no-variable" => Err(format!("API key '{id}' has no value")),
            _ => Ok(key(id)),
        });
        keys_to_apply(
            resolved.collect(),
            |keys| match keys.iter().any(|key| key.id == "forbidden") {
                true => Err("that key is not allowed".to_string()),
                false => Ok(()),
            },
            &self.keys,
        )
    }
    fn apply(&self, config: &Config, keys: Vec<ResolvedApiKey<Admin>>) -> ReloadInfo {
        let mut running = self.state.running.lock().unwrap();
        let jobs = SectionDelta::between(&running.jobs, &config.jobs);
        *running = config.clone();
        ReloadInfo {
            applied: changed_keys([("jobs", !jobs.is_empty())]),
            jobs,
            api_keys: swap_keys(&self.keys, &self.state.sessions, keys),
        }
    }
    fn count(&self, _metric: ConfigMetric, _outcome: &'static str) {}
}

config_rs::config_handlers! {
    state: Arc<AppState>,
    auth: AuthContext,
    keys: ApiKeys,
    host: Host,
    summary: ConfigSummary,
    report: ReloadInfo,
    file: "Path inside the configuration directory, e.g. jobs/nightly.yaml (slashes allowed)",
}

#[derive(OpenApi)]
#[openapi(paths(
    get_config,
    get_config_file,
    put_config,
    put_config_file,
    delete_config_file,
    validate_config,
    reload_config
))]
struct ApiDoc;

// ----------------------------------------------------------------- the tests

fn key(id: &str) -> ResolvedApiKey<Admin> {
    ResolvedApiKey {
        id: id.to_string(),
        name: id.to_string(),
        secret: format!("secret-{id}"),
        permissions: Admin(true),
    }
}

struct Service {
    _dir: tempfile::TempDir,
    state: Arc<AppState>,
    keys: ApiKeys,
    router: Router,
}

// A service running a directory with one job and one API key, "ops".
fn service() -> Service {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write("config.yaml", "port: 1\nconfig_api: {enabled: true}\n");
    write("jobs.yaml", "jobs:\n  - {name: nightly, run: a}\n");
    write("keys.yaml", "api_keys:\n  - name: ops\n");

    let state = Arc::new(AppState {
        store: Arc::new(FsConfigStore::new(dir.path(), load)),
        running: Mutex::new(load(dir.path()).unwrap()),
        sessions: SessionStore::new(),
    });
    let keys = ApiKeys::new(Arc::new(ApiKeyRegistry::new(vec![key("ops")])));
    let auth = AuthContext {
        key_name: Some("ops".to_string()),
        key_id: Some("ops".to_string()),
        permissions: Admin(true),
        method: AuthMethod::ApiKey,
    };
    let router = Router::new()
        .route("/api/v1/config", get(get_config).put(put_config))
        .route("/api/v1/config/validate", post(validate_config))
        .route("/api/v1/config/reload", post(reload_config))
        .route(
            "/api/v1/config/{*file}",
            get(get_config_file)
                .put(put_config_file)
                .delete(delete_config_file),
        )
        .layer(axum::Extension(auth))
        .layer(axum::Extension(keys.clone()))
        .with_state(Arc::clone(&state));
    Service {
        _dir: dir,
        state,
        keys,
        router,
    }
}

impl Service {
    async fn send(&self, method: &str, path: &str, body: &str) -> (StatusCode, String) {
        let mut request = Request::builder().method(method).uri(path);
        // An optional JSON body is absent only when nothing claims to be one
        if !body.is_empty() {
            request = request.header("content-type", "application/json");
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }
}

#[tokio::test]
async fn the_seven_routes_answer() {
    let service = service();

    let (status, body) = service.send("GET", "/api/v1/config", "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"valid\":true"), "{body}");

    let (status, body) = service.send("GET", "/api/v1/config/jobs.yaml", "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("nightly"), "{body}");

    // Written and not reloaded, then reloaded
    let jobs = "jobs:\n  - {name: nightly, run: b}\n  - {name: weekly, run: c}\n";
    let (status, body) = service.send("PUT", "/api/v1/config/jobs.yaml", jobs).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"reload_pending\":true"), "{body}");
    let (status, body) = service.send("POST", "/api/v1/config/reload", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        "{\"applied\":[\"jobs\"],\"jobs\":{\"added\":[\"weekly\"],\"changed\":[\"nightly\"]},\"api_keys\":1}"
    );

    let (status, body) = service.send("POST", "/api/v1/config/validate", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "{\"valid\":true,\"summary\":{\"jobs\":2}}");

    let push = "{\"files\": {\"more.yaml\": \"jobs: [{name: extra, run: d}]\"}}";
    let (status, body) = service
        .send("PUT", "/api/v1/config?reload=true", push)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"added\":[\"extra\"]"), "{body}");

    let path = "/api/v1/config/more.yaml?reload=true";
    let (status, body) = service.send("DELETE", path, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"removed\":[\"extra\"]"), "{body}");
}

#[tokio::test]
async fn a_reload_swaps_the_keys_and_ends_the_sessions_of_the_ones_that_left() {
    let service = service();
    let session = service.state.sessions.create(
        "ops".to_string(),
        SessionKind::ApiKey,
        Some("ops".to_string()),
        Admin(true),
        Duration::from_secs(60),
    );
    assert!(service.state.sessions.get(&session.token).is_some());

    let path = "/api/v1/config/keys.yaml?reload=true";
    let body = "api_keys:\n  - name: other\n  - name: third\n";
    let (status, answer) = service.send("PUT", path, body).await;
    assert_eq!(status, StatusCode::OK);
    assert!(answer.contains("\"api_keys\":2"), "{answer}");
    assert_eq!(service.keys.0.len(), 2);
    assert!(service.state.sessions.get(&session.token).is_none());
}

#[tokio::test]
async fn a_reload_that_would_lock_out_or_open_up_is_refused_before_anything_lands() {
    let service = service();
    for (name, message) in [
        (
            Some("no-variable"),
            "the configuration cannot be applied: API key 'no-variable' has no value",
        ),
        (
            Some("forbidden"),
            "refusing to reload: that key is not allowed",
        ),
        (
            None,
            "refusing to reload: this configuration declares no API keys",
        ),
    ] {
        let body = name.map_or("api_keys: []\n".to_string(), |name| {
            format!("api_keys:\n  - name: {name}\n")
        });
        let path = "/api/v1/config/keys.yaml?reload=true";
        let (status, answer) = service.send("PUT", path, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(answer.contains(message), "{answer}");
    }
    let (_, body) = service.send("GET", "/api/v1/config/keys.yaml", "").await;
    assert!(body.contains("ops"), "{body}");
    assert_eq!(service.keys.0.len(), 1);
}

#[test]
fn the_document_names_the_service_s_own_types() {
    let doc = serde_json::to_value(ApiDoc::openapi()).unwrap();
    let schemas = &doc["components"]["schemas"];
    for name in [
        "ConfigBundle",
        "ConfigInventory",
        "ConfigRejected",
        "ConfigSummary",
        "DeltaInfo",
        "ErrorBody",
        "ReloadInfo",
        "ValidationResult_ConfigSummary",
        "WriteResult_ConfigSummary_ReloadInfo",
    ] {
        assert!(schemas.get(name).is_some(), "{name} in {schemas:#}");
    }
    let file = &doc["paths"]["/api/v1/config/{file}"]["put"]["parameters"][0];
    assert_eq!(file["name"], "file");
    assert!(file["description"].as_str().unwrap().contains("nightly"));
}
