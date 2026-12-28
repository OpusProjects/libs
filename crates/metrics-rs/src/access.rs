use auth_rs::http::{
    ApiKeys, Permission, Rejection, Sessions, cookie_value, match_token, presented_token,
};
use axum::http::HeaderMap;
use axum::http::header::COOKIE;

// Whether this request may read /metrics on a service that does not leave it
// public (scrapers often carry no key, so many do).
//
// A function for the handler rather than a middleware around the route, which
// is what lets the setting reload: the route is always registered public, and
// the handler asks its current configuration on every scrape. With no keys
// configured, authentication is off in the whole API, and here too: the same
// rule `require_api_key` applies.
//
// `cookie` is the service's session cookie name. `sessions` is None where the
// service mounts no session store.
pub fn authorize<P: Permission>(
    cookie: &str,
    headers: &HeaderMap,
    keys: &ApiKeys<P>,
    sessions: Option<&Sessions<P>>,
) -> Result<(), Rejection> {
    let keys = keys.0.load();
    if keys.is_empty() {
        return Ok(());
    }
    if let Some(token) = presented_token(headers) {
        return match match_token(token, &keys) {
            Some(_) => Ok(()),
            None => Err(Rejection::InvalidApiKey),
        };
    }
    // No key in a header: a browser signed in to this instance reads it with
    // its session, like any other route. A read, so no CSRF token is asked for.
    let signed_in = sessions.is_some_and(|sessions| {
        headers
            .get(COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|cookies| cookie_value(cookies, cookie))
            .and_then(|token| sessions.0.get(token))
            .is_some()
    });
    if signed_in {
        Ok(())
    } else {
        Err(Rejection::MissingApiKey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth_rs::http::{ApiKeyRegistry, ResolvedApiKey, SessionKind, SessionStore};
    use std::sync::Arc;
    use std::time::Duration;

    #[derive(Clone)]
    struct Admin;

    impl Permission for Admin {
        fn admin() -> Self {
            Admin
        }
    }

    const NAME: &str = "example_session";

    fn keys(secrets: &[&str]) -> ApiKeys<Admin> {
        let keys = secrets.iter().map(|secret| ResolvedApiKey {
            id: "scraper".to_string(),
            name: "scraper".to_string(),
            secret: secret.to_string(),
            permissions: Admin::admin(),
        });
        ApiKeys::new(Arc::new(ApiKeyRegistry::new(keys.collect())))
    }

    fn headers(name: &'static str, value: &str) -> HeaderMap {
        HeaderMap::from_iter([(name.parse().unwrap(), value.parse().unwrap())])
    }

    #[test]
    fn with_no_keys_configured_everyone_reads_it() {
        let open = keys(&[]);
        assert_eq!(authorize(NAME, &HeaderMap::new(), &open, None), Ok(()));
        let any = headers("x-api-key", "whatever");
        assert_eq!(authorize(NAME, &any, &open, None), Ok(()));
    }

    #[test]
    fn a_key_is_accepted_in_either_header() {
        let keys = keys(&["secret"]);
        for headers in [
            headers("x-api-key", "secret"),
            headers("authorization", "Bearer secret"),
        ] {
            assert_eq!(authorize(NAME, &headers, &keys, None), Ok(()));
        }
    }

    #[test]
    fn a_wrong_key_and_no_key_are_told_apart() {
        let keys = keys(&["secret"]);
        assert_eq!(
            authorize(NAME, &headers("x-api-key", "wrong"), &keys, None),
            Err(Rejection::InvalidApiKey)
        );
        assert_eq!(
            authorize(NAME, &HeaderMap::new(), &keys, None),
            Err(Rejection::MissingApiKey)
        );
    }

    #[test]
    fn a_signed_in_browser_reads_it_with_its_session() {
        let keys = keys(&["secret"]);
        let store = Arc::new(SessionStore::new());
        let issued = store.create(
            "jdoe".into(),
            SessionKind::Directory,
            None,
            Admin,
            Duration::from_secs(60),
        );
        let sessions = Sessions::new(store);
        let ask = |headers: &HeaderMap| authorize(NAME, headers, &keys, Some(&sessions));

        let cookie = format!("theme=dark; {NAME}={}", issued.token);
        assert_eq!(ask(&headers("cookie", &cookie)), Ok(()));

        // A stale session, the cookie of another service, and no cookie
        let stale = headers("cookie", &format!("{NAME}=stale"));
        assert_eq!(ask(&stale), Err(Rejection::MissingApiKey));
        let other = headers("cookie", &format!("other_session={}", issued.token));
        assert_eq!(ask(&other), Err(Rejection::MissingApiKey));
        assert_eq!(ask(&HeaderMap::new()), Err(Rejection::MissingApiKey));

        // A wrong key is not saved by a good session
        let mut both = headers("cookie", &cookie);
        both.insert("x-api-key", "wrong".parse().unwrap());
        assert_eq!(ask(&both), Err(Rejection::InvalidApiKey));
    }
}
