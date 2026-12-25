use std::collections::BTreeMap;

use serde::Serialize;
use utoipa::ToSchema;

use crate::delivery::Delivery;
use crate::topic::Topic;
use crate::webhook::{ContentType, Webhook};

// What a listing and a detail page answer about a webhook. Everything a person
// needs to see which one it is and whether it works, and nothing that could be
// a secret: an address without its path, header names without their values.
//
// The types take the service's part as plain parameters: `E` its events, `S`
// its keys (Topic::Shown) and `A` what a delivery was about (Topic::About). A
// service names its own once and uses the short name everywhere:
//
//   pub type WebhookSummary = webhooks_rs::WebhookSummary<Event, Shown, About>;

#[derive(Debug, Serialize, ToSchema)]
pub struct WebhookSummary<E, S, A> {
    /// The item's identity, as in the configuration
    pub name: String,
    pub description: Option<String>,
    pub enabled: bool,
    pub labels: BTreeMap<String, String>,
    pub events: Vec<E>,
    #[serde(flatten)]
    #[schema(inline)]
    pub topic: S,
    /// Where it sends: scheme and host only, never a path or query, which
    /// can carry a receiver's secret
    pub destination: String,
    /// Every credential it reads: its own, a signature's, a client
    /// certificate's
    pub credentials: Vec<String>,
    /// How long one attempt may take, and how many attempts a send makes
    pub timeout_seconds: u64,
    pub attempts: u32,
    pub request: RequestInfo,
    /// The last send since this process started, if any
    pub last: Option<Delivery<A>>,
}

// How it sends, without a value that could be secret: header names, never
// their values.
#[derive(Debug, Serialize, ToSchema)]
pub struct RequestInfo {
    pub method: String,
    /// none, bearer, basic, header, query, oauth2 or login
    pub auth: String,
    pub headers: Vec<String>,
    pub query: Vec<String>,
    pub content_type: ContentType,
    /// true: a body template; false: the event message as it is
    pub templated: bool,
    pub signature_header: Option<String>,
    /// Whether it follows what it started until a condition holds
    pub waits: bool,
    pub rate_limit: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WebhookDetail<E, S, A> {
    #[serde(flatten)]
    pub summary: WebhookSummary<E, S, A>,
    /// Its sends since this process started, newest first, at most 50.
    /// Retries of one message count as one send
    pub history: Vec<Delivery<A>>,
}

impl<T: Topic> Webhook<T> {
    // One webhook as the list shows it. `has_token` is whether its credential
    // holds a `token`, which only the service's loader can tell: without
    // `auth`, that is what makes a request carry a bearer token.
    pub fn summary(
        &self,
        id: &str,
        has_token: bool,
        last: Option<Delivery<T::About>>,
    ) -> WebhookSummary<T::Event, T::Shown, T::About> {
        let http = &self.webhook.http;
        let auth = match &http.auth {
            Some(auth) => auth.name(),
            None if has_token => "bearer",
            None => "none",
        };
        WebhookSummary {
            name: id.to_string(),
            description: self.description.clone(),
            enabled: self.enabled,
            labels: self.labels.clone(),
            events: self.events.clone(),
            topic: self.topic.shown(),
            destination: self.destination(),
            credentials: self.credentials().into_iter().cloned().collect(),
            timeout_seconds: self.timeout_seconds,
            attempts: self.retry.attempts,
            request: RequestInfo {
                method: http.method_or("POST").to_string(),
                auth: auth.to_string(),
                headers: http.headers.keys().cloned().collect(),
                query: http.query.keys().cloned().collect(),
                content_type: self.webhook.content_type,
                templated: self.webhook.body.is_some(),
                signature_header: http.signature.as_ref().map(|s| s.header.clone()),
                waits: self.webhook.wait.is_some(),
                rate_limit: http
                    .rate_limit
                    .map(|r| format!("{} per {}s", r.requests, r.per_seconds)),
            },
            last,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::example::{About, Event, Orders, Shown};
    use serde_json::json;

    fn webhook(yaml: &str) -> Webhook<Orders> {
        serde_saphyr::from_str(&format!("shop: madrid\nevents: [order_failed]\n{yaml}")).unwrap()
    }

    // The answer as a client reads it: flat, and without a single value that
    // was written to authenticate.
    #[test]
    fn a_detail_shows_how_it_sends_and_no_secret() {
        let w = webhook(
            "credential: cred-hook\nlabels: {team: ops}\nwebhook:\n  url: https://u:p@x.example.com/s3cret?k=s3cret\n  headers: {X-Team: s3cret}\n  query: {key: s3cret}\n  signature: {}\n  rate_limit: {requests: 5, per_seconds: 1}\n  body: hello\n",
        );
        let detail = WebhookDetail {
            summary: w.summary("w", true, None),
            history: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(detail).unwrap(),
            json!({
                "name": "w",
                "description": null,
                "enabled": true,
                "labels": {"team": "ops"},
                "events": ["order_failed"],
                "shop": "madrid",
                "destination": "https://x.example.com",
                "credentials": ["cred-hook"],
                "timeout_seconds": 30,
                "attempts": 4,
                "request": {
                    "method": "POST",
                    "auth": "bearer",
                    "headers": ["X-Team"],
                    "query": ["key"],
                    "content_type": "json",
                    "templated": true,
                    "signature_header": "X-Hub-Signature-256",
                    "waits": false,
                    "rate_limit": "5 per 1s",
                },
                "last": null,
                "history": [],
            })
        );
    }

    #[test]
    fn the_auth_shown_is_the_one_a_request_uses() {
        for (yaml, has_token, expected) in [
            ("  auth: basic\n", true, "basic"),
            ("", true, "bearer"),
            ("", false, "none"),
        ] {
            let w = webhook(&format!("webhook:\n  url: https://x\n{yaml}"));
            assert_eq!(w.summary("w", has_token, None).request.auth, expected);
        }
    }

    // The schemas are part of each service's OpenAPI document: the service's
    // fields are in them, beside the shared ones.
    #[test]
    fn the_schemas_have_the_services_fields() {
        use utoipa::PartialSchema;
        type Detail = WebhookDetail<Event, Shown, About>;
        let mut schemas = Vec::new();
        <Detail as ToSchema>::schemas(&mut schemas);
        schemas.push(("Detail".to_string(), Detail::schema()));
        let text = serde_json::to_string(&schemas).unwrap();
        for field in [
            "shop",
            "order",
            "destination",
            "history",
            "signature_header",
        ] {
            assert!(text.contains(&format!("\"{field}\":")), "{field}: {text}");
        }
    }
}
