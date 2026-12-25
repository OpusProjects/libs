use serde_json::{Map, Value, json};

use http_rs::Payload;
use http_rs::engine::unix_now;
use http_rs::template::{Scope, as_text};

use crate::topic::Topic;
use crate::webhook::{ContentType, Webhook};

// What happened, as the JSON object a receiver gets. The service writes it,
// with a value for the fields it named in Topic::EVENT_FIELDS; the crate reads
// only `event` from it, the name the history and the metrics show.
pub type Message = Map<String, Value>;

pub(crate) fn event_of(message: &Message) -> String {
    let event = message.get("event").and_then(Value::as_str);
    event.unwrap_or_default().to_string()
}

// The message a "Send test" sends: the real shape, marked as a test. `own`
// holds the service's fields, as a real message would have them; `base_url` is
// where the service's UI is, for a link in the text.
pub fn test_message(webhook_id: &str, base_url: Option<&str>, own: Message) -> Message {
    let mut message = own;
    message.insert("event".into(), json!("test"));
    message.insert("webhook".into(), json!(webhook_id));
    message.insert("description".into(), json!("A test send"));
    message.insert("at".into(), json!(rfc3339(unix_now())));
    message.insert("url".into(), json!(base_url));
    message
}

// Whole seconds in UTC with a Z, e.g. 2026-11-17T10:00:00Z: jiff's own
// format for a timestamp with no fraction. Empty past the year 9999.
pub fn rfc3339(unix_seconds: u64) -> String {
    jiff::Timestamp::from_second(unix_seconds as i64)
        .map(|t| t.to_string())
        .unwrap_or_default()
}

// What one webhook sends for one message: its body, written as its
// content_type says, and the event's name in a header. Pure.
pub fn payload<T: Topic>(webhook: &Webhook<T>, message: &Message, event_header: &str) -> Payload {
    let request = &webhook.webhook;
    let method = request.http.method_or("POST").to_string();
    let headers = vec![(event_header.to_string(), event_of(message))];
    if method == "GET" || method == "HEAD" {
        return Payload {
            method,
            body: None,
            headers,
        };
    }
    // Only the event: a body never reads the credential, whatever it names.
    let scope = Scope::new().with("event", Value::Object(message.clone()));
    let content = match &request.body {
        None => Value::Object(message.clone()),
        Some(template) => scope.render(template),
    };
    let bytes = match request.content_type {
        ContentType::Json => content.to_string().into_bytes(),
        ContentType::Form => {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            // Load refused any other shape with content_type form.
            for (name, value) in content.as_object().into_iter().flatten() {
                form.append_pair(name, &as_text(value));
            }
            form.finish().into_bytes()
        }
        ContentType::Text => as_text(&content).into_bytes(),
    };
    Payload {
        method,
        body: Some((bytes, request.content_type.mime().to_string())),
        headers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::example::Orders;

    // One webhook's payload for a failed order, from the rest of its block.
    fn sent(webhook: &str) -> Payload {
        let webhook: Webhook<Orders> = serde_saphyr::from_str(&format!(
            "shop: madrid\nevents: [order_failed]\nwebhook:\n  url: https://x\n{webhook}"
        ))
        .unwrap();
        payload(&webhook, &a_message(), "X-Example-Event")
    }

    fn a_message() -> Message {
        let mut message = test_message("w", Some("https://shop.example.com"), Message::new());
        for (key, value) in [
            ("event", json!("order_failed")),
            ("order", json!(7)),
            ("shop", json!("madrid")),
            ("lines", json!(["a", "b"])),
        ] {
            message.insert(key.into(), value);
        }
        message
    }

    #[test]
    fn times_are_whole_seconds_in_utc() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_763_373_600), "2025-11-17T10:00:00Z");
        assert_eq!(rfc3339(u64::MAX >> 1), "");
    }

    // The service's fields stay, and what makes it a test wins over them.
    #[test]
    fn a_test_message_has_the_services_fields_and_says_it_is_a_test() {
        let own = Message::from_iter([
            ("order".to_string(), Value::Null),
            ("event".to_string(), Value::Null),
        ]);
        let mut message = test_message("w", None, own);
        let at = message.remove("at").unwrap();
        assert!(at.as_str().unwrap().ends_with('Z'), "{at}");
        assert_eq!(
            Value::Object(message),
            json!({
                "event": "test",
                "webhook": "w",
                "description": "A test send",
                "url": null,
                "order": null,
            })
        );
    }

    #[test]
    fn the_body_is_shaped_by_its_template_and_content_type() {
        let plain = sent("");
        let (bytes, mime) = plain.body.unwrap();
        assert_eq!(
            (plain.method.as_str(), mime.as_str()),
            ("POST", "application/json")
        );
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["order"], 7);
        assert_eq!(body["url"], "https://shop.example.com");
        assert_eq!(
            plain.headers,
            [("X-Example-Event".to_string(), "order_failed".to_string())]
        );

        let shaped = sent(
            "  body:\n    all: $event\n    id: $event.order\n    text: \"$event.shop: ${event.order}!\"\n",
        );
        let body: Value = serde_json::from_slice(&shaped.body.unwrap().0).unwrap();
        assert_eq!(body["all"]["shop"], "madrid");
        assert_eq!(body["id"], 7, "a value alone keeps its type");
        assert_eq!(body["text"], "madrid: 7!");

        let form = sent(
            "  content_type: form\n  body: {shop: $event.shop, lines: $event.lines, why: no stock}\n",
        );
        let (bytes, mime) = form.body.unwrap();
        assert_eq!(mime, "application/x-www-form-urlencoded");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "lines=%5B%22a%22%2C%22b%22%5D&shop=madrid&why=no+stock"
        );

        let text = sent("  content_type: text\n  body: \"$event.shop failed\"\n");
        let (bytes, mime) = text.body.unwrap();
        assert_eq!(mime, "text/plain; charset=utf-8");
        assert_eq!(bytes, b"madrid failed");

        for method in ["GET", "HEAD"] {
            assert!(sent(&format!("  method: {method}\n")).body.is_none());
        }
    }
}
