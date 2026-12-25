use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use http_rs::spec::{self, Contexts, HttpSpec, Retry, Wait};
use http_rs::template::{self, Allowed};

use crate::topic::Topic;

// A webhook: which events it wants, and the HTTP request that tells them.
// Generic in both senses. Any receiver that takes an HTTP request will do,
// shaped by `webhook.body` into whatever it expects; and `T` is the service's
// own part, the keys that choose among its events (see Topic).
//
//   webhooks:
//     - name: notify-oncall
//       events: [order_failed]
//       shop: madrid                       # the service's own key
//       credential: cred-oncall
//       webhook:
//         url: $credential.url
//         body: {text: "Order $event.order: $event.event"}
#[derive(Debug, Clone, PartialEq)]
pub struct Webhook<T: Topic> {
    pub description: Option<String>,
    // Off: kept in the configuration, never sent.
    pub enabled: bool,
    // Free-form, for finding items in the UI and the API.
    pub labels: BTreeMap<String, String>,
    pub events: Vec<T::Event>,
    // The service's own keys.
    pub topic: T,
    // Read per send: `auth` and `signature` say which fields go where.
    pub credential: Option<String>,
    pub timeout_seconds: u64,
    pub retry: Retry,
    pub webhook: WebhookRequest,
}

// The shared keys, as serde reads them. The names here and the ones in
// SHARED_FIELDS are the same list: a test holds them together.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared<E> {
    #[serde(default)]
    description: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    events: Vec<E>,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default = "default_timeout_seconds")]
    timeout_seconds: u64,
    #[serde(default)]
    retry: Retry,
    webhook: WebhookRequest,
}

const SHARED_FIELDS: [&str; 8] = [
    "description",
    "enabled",
    "labels",
    "events",
    "credential",
    "timeout_seconds",
    "retry",
    "webhook",
];

// Written by hand because serde cannot do it: `#[serde(flatten)]` puts one
// struct's keys beside another's, but it does not work together with
// `deny_unknown_fields`, and a typo in a key must fail the load. So the map is
// split by name, and each half is then read strictly.
impl<'de, T: Topic> Deserialize<'de> for Webhook<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut shared = Map::<String, Value>::deserialize(deserializer)?;
        let known = || SHARED_FIELDS.iter().chain(T::FIELDS);
        // Before either half is read, and naming the keys of both: a half on
        // its own would offer only the keys it has.
        if let Some(key) = shared.keys().find(|key| !known().any(|k| k == key)) {
            let names: Vec<String> = known().map(|name| format!("`{name}`")).collect();
            return Err(D::Error::custom(format!(
                "unknown field `{key}`, expected one of {}",
                names.join(", ")
            )));
        }
        let own: Map<String, Value> = T::FIELDS
            .iter()
            .filter_map(|field| shared.remove_entry(*field))
            .collect();
        let topic = serde_json::from_value(Value::Object(own)).map_err(D::Error::custom)?;
        let shared: Shared<T::Event> =
            serde_json::from_value(Value::Object(shared)).map_err(D::Error::custom)?;
        Ok(Self {
            description: shared.description,
            enabled: shared.enabled,
            labels: shared.labels,
            events: shared.events,
            topic,
            credential: shared.credential,
            timeout_seconds: shared.timeout_seconds,
            retry: shared.retry,
            webhook: shared.webhook,
        })
    }
}

// The request: the shared HTTP settings plus what a webhook sends.
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookRequest {
    pub http: HttpSpec,
    pub content_type: ContentType,
    // A template over $event; left out, the event message as it is.
    pub body: Option<Value>,
    pub wait: Option<Wait>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookOwn {
    #[serde(default)]
    content_type: ContentType,
    #[serde(default)]
    body: Option<Value>,
    #[serde(default)]
    wait: Option<Wait>,
}

impl<'de> Deserialize<'de> for WebhookRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (http, own): (HttpSpec, WebhookOwn) = spec::split(deserializer)?;
        Ok(Self {
            http,
            content_type: own.content_type,
            body: own.body,
            wait: own.wait,
        })
    }
}

// How the body is written. json: as JSON. form: a mapping, URL-encoded
// (application/x-www-form-urlencoded), nested values as JSON. text: the
// body's text as it is (text/plain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    #[default]
    Json,
    Form,
    Text,
}

impl ContentType {
    pub fn mime(self) -> &'static str {
        match self {
            ContentType::Json => "application/json",
            ContentType::Form => "application/x-www-form-urlencoded",
            ContentType::Text => "text/plain; charset=utf-8",
        }
    }
}

fn yes() -> bool {
    true
}

fn default_timeout_seconds() -> u64 {
    30
}

impl<T: Topic> Webhook<T> {
    // Everything wrong with this item on its own; what it names elsewhere in
    // the configuration (its credentials, the service's own items) is checked
    // by the loader, which knows them.
    pub fn errors(&self, id: &str) -> Vec<String> {
        let fields = [("event", T::EVENT_FIELDS)];
        let event = Allowed {
            roots: &["event"],
            fields: &fields,
        };
        let mut errors = Vec::new();
        if self.events.is_empty() {
            errors.push("needs at least one event".to_string());
        }
        errors.extend(self.topic.errors(&self.events));
        let request = &self.webhook;
        errors.extend(request.http.errors(
            "webhook",
            self.credential.is_some(),
            &Contexts {
                // The URL alone may also read the credential: a chat channel's
                // address is itself the secret. Nothing else may, so a body
                // can never carry one.
                url: Allowed {
                    roots: &["event", "credential"],
                    fields: &fields,
                },
                request: Allowed {
                    roots: event.roots,
                    fields: event.fields,
                },
            },
        ));
        if self.credential.is_none() && request.http.url.contains("$credential") {
            errors.push("webhook.url reads $credential: it needs the item's `credential`".into());
        }
        if let Some(body) = &request.body {
            errors.extend(template::errors("webhook.body", body, &event));
            match (request.content_type, body) {
                (ContentType::Form, Value::Object(_)) => {}
                (ContentType::Form, _) => errors.push(
                    "webhook.body must be a mapping with content_type form: its keys are the \
                     form's fields"
                        .to_string(),
                ),
                (ContentType::Text, Value::String(_)) => {}
                (ContentType::Text, _) => {
                    errors.push("webhook.body must be text with content_type text".to_string())
                }
                (ContentType::Json, _) => {}
            }
        }
        let method = request.http.method_or("POST");
        if matches!(method, "GET" | "HEAD") && request.body.is_some() {
            errors.push(format!(
                "webhook.body is set but webhook.method {method} sends none"
            ));
        }
        if let Some(wait) = &request.wait {
            errors.extend(wait.errors("webhook", T::EVENT_FIELDS));
        }
        errors.extend(spec::timeout_errors(self.timeout_seconds));
        errors.extend(spec::retry_errors(&self.retry));
        errors
            .into_iter()
            .map(|e| format!("Webhook '{id}': {e}"))
            .collect()
    }

    // Every credential it reads: its own, the signature's, the TLS client
    // certificate's.
    pub fn credentials(&self) -> Vec<&String> {
        self.credential
            .iter()
            .chain(self.webhook.http.extra_credentials())
            .collect()
    }

    // Whether it is on and lists `event`. The service adds its own condition,
    // the one its keys are for (a shop, some labels).
    pub fn tells(&self, event: T::Event) -> bool {
        self.enabled && self.events.contains(&event)
    }

    // Where it sends, without anything a URL can carry that is secret: a
    // chat webhook's path or query is often the credential itself.
    pub fn destination(&self) -> String {
        spec::origin(&self.webhook.http.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::example::{Event, Orders};

    fn parse(yaml: &str) -> Webhook<Orders> {
        serde_saphyr::from_str(yaml).unwrap()
    }

    const BASE: &str = "shop: madrid\nevents: [order_placed, order_failed]\n";

    #[test]
    fn a_webhook_needs_only_its_topic_events_and_a_url() {
        let w = parse(&format!("{BASE}webhook:\n  url: https://x.example.com/h\n"));
        assert!(w.errors("w").is_empty(), "{:?}", w.errors("w"));
        assert!(w.enabled);
        assert_eq!(w.topic.shop, "madrid");
        assert_eq!(w.webhook.http.method_or("POST"), "POST");
        assert_eq!(w.webhook.content_type, ContentType::Json);
        assert_eq!((w.timeout_seconds, w.retry.attempts), (30, 4));
        assert_eq!(w.destination(), "https://x.example.com");
    }

    #[test]
    fn every_option_parses() {
        let w = parse(&format!(
            "{BASE}description: All of it\nenabled: false\nlabels: {{team: ops}}\nabove: 10\ncredential: cred-hook\ntimeout_seconds: 10\nretry: {{attempts: 2, backoff: fixed, initial_delay_seconds: 5, max_delay_seconds: 5}}\nwebhook:\n  url: https://jobs.example.com/api/launch/\n  method: POST\n  headers: {{X-Team: ops}}\n  query: {{dry: 'false'}}\n  auth: bearer\n  signature: {{header: X-Signature, algorithm: sha512, encoding: base64, timestamp_header: X-Timestamp}}\n  success_status: [201]\n  retry_on_status: [503]\n  follow_redirects: true\n  tls: {{ca_file: /etc/ca.pem, client_credential: cred-mtls}}\n  proxy: http://proxy:3128\n  rate_limit: {{requests: 5, per_seconds: 1}}\n  content_type: json\n  body:\n    limit: web\n    extra_vars: {{order: $event, site: madrid}}\n  wait:\n    url: https://jobs.example.com$response.url\n    until: $poll.status == successful\n    fail_if: $poll.status in [failed, error, canceled]\n    interval_seconds: 5\n    timeout_seconds: 600\n"
        ));
        assert!(w.errors("w").is_empty(), "{:?}", w.errors("w"));
        assert!(!w.enabled);
        assert_eq!(w.credentials(), ["cred-hook", "cred-mtls"]);
    }

    #[test]
    fn templates_and_shapes_are_checked() {
        for (webhook, expected) in [
            ("body: {a: $event.odrer}", "$event.odrer"),
            ("body: {a: $file}", "webhook.body names $file"),
            ("body: {a: $credential.token}", "$credential.token"),
            ("content_type: form\n  body: [a]", "must be a mapping"),
            ("content_type: form\n  body: {a: b}", ""),
            ("content_type: text\n  body: {a: 1}", "must be text"),
            ("content_type: text\n  body: hello", ""),
            ("method: GET\n  body: x", "webhook.method GET sends none"),
            ("method: HEAD\n  body: x", "webhook.method HEAD sends none"),
        ] {
            let w = parse(&format!(
                "{BASE}webhook:\n  url: https://x.example.com\n  {webhook}\n"
            ));
            let errors = w.errors("w");
            assert_eq!(errors.is_empty(), expected.is_empty(), "{errors:?}");
            assert!(errors.join("\n").contains(expected), "{errors:?}");
        }
    }

    // The item's own checks and the service's, all at once and all with the
    // item's name.
    #[test]
    fn every_problem_is_told_at_once() {
        let w = parse(
            "shop: madrid\nabove: 10\nevents: []\ntimeout_seconds: 0\nretry: {attempts: 0}\nwebhook:\n  url: https://x\n",
        );
        assert_eq!(
            w.errors("w"),
            [
                "Webhook 'w': needs at least one event",
                "Webhook 'w': above needs the order_placed event",
                "Webhook 'w': timeout_seconds must be between 1 and 300",
                "Webhook 'w': retry.attempts must be between 1 and 11 (the first try included)",
            ]
        );
    }

    #[test]
    fn unknown_keys_fail_in_every_part() {
        for (yaml, expected) in [
            (
                format!("{BASE}webhook:\n  url: https://x\n  bdoy: x\n"),
                "unknown field `bdoy`, expected one of `content_type`, `body`, `wait`",
            ),
            (
                format!("{BASE}webhook:\n  url: https://x\n  tls: {{cafile: x}}\n"),
                "unknown field `cafile`",
            ),
            (
                format!("{BASE}type: webhook\nwebhook:\n  url: https://x\n"),
                "unknown field `type`, expected one of `description`, `enabled`, `labels`, \
                 `events`, `credential`, `timeout_seconds`, `retry`, `webhook`, `shop`, `above`",
            ),
            (
                "shop: m\nevents: [something_else]\nwebhook:\n  url: https://x\n".to_string(),
                "unknown variant `something_else`",
            ),
            (
                "events: [order_placed]\nwebhook:\n  url: https://x\n".to_string(),
                "missing field `shop`",
            ),
            (format!("{BASE}\n"), "missing field `webhook`"),
            ("[]".to_string(), "expected mapping"),
        ] {
            let e = serde_saphyr::from_str::<Webhook<Orders>>(&yaml).unwrap_err();
            assert!(e.to_string().contains(expected), "{yaml}: {e}");
        }
    }

    // SHARED_FIELDS is written twice, here and as Shared's fields: a name in
    // one and not in the other would refuse a good key or let serde refuse it
    // without naming the service's.
    #[test]
    fn the_shared_fields_are_the_ones_serde_reads() {
        let refused = serde_json::from_str::<Shared<Event>>(r#"{"nope": 1}"#)
            .err()
            .unwrap()
            .to_string();
        let names: Vec<String> = SHARED_FIELDS.iter().map(|f| format!("`{f}`")).collect();
        let expected = format!("expected one of {} at", names.join(", "));
        assert!(refused.contains(&expected), "{refused}");
    }

    #[test]
    fn a_secret_address_comes_from_the_credential() {
        let w = parse(&format!(
            "{BASE}credential: cred-chat\nwebhook:\n  url: $credential.url\n"
        ));
        assert!(w.errors("w").is_empty(), "{:?}", w.errors("w"));
        assert_eq!(w.destination(), "$credential.url");
        let w = parse(&format!("{BASE}webhook:\n  url: $credential.url\n"));
        assert!(w.errors("w").join("").contains("needs the item's"));
        // Only the whole address, and only from the credential.
        for url in ["$event.url", "$credential", "x$credential.url"] {
            let w = parse(&format!(
                "{BASE}credential: cred-chat\nwebhook:\n  url: {url}\n"
            ));
            assert!(w.errors("w").join("").contains("must be an http"), "{url}");
        }
    }

    #[test]
    fn a_webhook_tells_the_events_it_lists_while_it_is_on() {
        let on = parse("shop: m\nevents: [order_failed]\nwebhook:\n  url: https://x\n");
        assert!(on.tells(Event::OrderFailed));
        assert!(!on.tells(Event::OrderPlaced));
        let off = Webhook {
            enabled: false,
            ..on
        };
        assert!(!off.tells(Event::OrderFailed));
    }
}
