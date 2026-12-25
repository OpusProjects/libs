use auth_rs::http::{ApiKeys, Permission, ResolvedApiKey, SessionStore};
use axum::http::StatusCode;
use web_rs::ApiError;

// The API keys across a reload: which ones a new configuration leaves in
// force, checked before anything is written, and putting them in force after.
// The two halves are what `ConfigHost::prepare` and `ConfigHost::apply` do
// about keys in every service.

fn conflict(message: String) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, message)
}

// Everything a reload has to be sure of BEFORE anything is committed.
//
// `resolved` is what the service made of the proposed configuration's keys,
// for two reasons: a key whose env var is missing must fail the whole operation
// rather than lock a consumer out after the files have landed, and a reload
// must not be able to turn authentication OFF on a process that had it. A
// directory with no keys is a legitimate configuration — it is how a fresh
// instance starts — but arriving at it under a running process, over an
// authenticated request, is indistinguishable from an accident and would leave
// the API open to anyone who can reach the port.
//
// `rule` is the service's own refusal, asked in between: a sign-in that makes
// no sense without keys, say. `FnOnce` is a closure that is called once.
pub fn keys_to_apply<P: Permission>(
    resolved: Result<Vec<ResolvedApiKey<P>>, String>,
    rule: impl FnOnce(&[ResolvedApiKey<P>]) -> Result<(), String>,
    running: &ApiKeys<P>,
) -> Result<Vec<ResolvedApiKey<P>>, ApiError> {
    let keys =
        resolved.map_err(|e| conflict(format!("the configuration cannot be applied: {e}")))?;

    rule(&keys).map_err(|e| conflict(format!("refusing to reload: {e}")))?;

    if keys.is_empty() && !running.0.is_empty() {
        return Err(conflict(
            "refusing to reload: this configuration declares no API keys, which \
             would leave the running API without authentication. Write the file \
             and restart the instance if that is really the intent"
                .to_string(),
        ));
    }

    Ok(keys)
}

// Swap the API keys in force, and end the browser sessions of any key that no
// longer exists. Answers how many keys are in force now.
//
// The two belong together. A reload is how a key is revoked, and a session is
// a handle on a key: without this, removing a key from the configuration and
// reloading would leave every browser already signed in with it working for the
// rest of its session, outliving the revocation.
pub fn swap_keys<P: Permission>(
    running: &ApiKeys<P>,
    sessions: &SessionStore<P>,
    keys: Vec<ResolvedApiKey<P>>,
) -> usize {
    // By identity: a key's label need not be unique.
    let live: Vec<String> = keys.iter().map(|key| key.id.clone()).collect();
    let count = keys.len();
    running.0.replace(keys);
    sessions.retain_keys(&live);
    count
}
