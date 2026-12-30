// A controller for the tests: a small HTTP server on 127.0.0.1 that answers what
// each test tells it to, and remembers what it was asked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ascender_rs::Runner;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct Asked {
    // "GET /api/v2/me/", with its query.
    pub what: String,
    pub headers: HeaderMap,
    pub body: String,
}

impl Asked {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

#[derive(Default)]
pub struct Controller {
    pub url: String,
    answers: Mutex<HashMap<String, (u16, String)>>,
    asked: Mutex<Vec<Asked>>,
}

impl Controller {
    pub async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let controller = Arc::new(Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            ..Self::default()
        });
        let answering = Arc::clone(&controller);
        let app = axum::Router::new().fallback(
            async move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
                let what = format!("{method} {uri}");
                let known = answering.answers.lock().unwrap().get(&what).cloned();
                answering.asked.lock().unwrap().push(Asked {
                    what,
                    headers,
                    body,
                });
                let (status, body) =
                    known.unwrap_or((404, json!({"detail": "Not found."}).to_string()));
                (StatusCode::from_u16(status).unwrap(), body)
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        controller
    }

    // From now on, this request gets this answer.
    pub fn answers(&self, what: &str, status: u16, body: impl ToString) {
        let (method, path) = what.split_once(' ').unwrap();
        self.answers.lock().unwrap().insert(
            format!("{method} /api/v2/{path}"),
            (status, body.to_string()),
        );
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    pub fn last(&self) -> Asked {
        self.asked().pop().expect("it was asked something")
    }

    // The item of a configuration that names it, with this credential. The
    // slash at the end is how people paste an address.
    pub fn runner(&self, credential: &str) -> Runner {
        serde_saphyr::from_str(&format!(
            "{{type: ascender, url: '{}/', credential: {credential}}}",
            self.url
        ))
        .unwrap()
    }
}
