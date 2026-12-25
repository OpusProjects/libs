# Webhooks

How a service uses the `webhooks-rs` crate: which events go where, the message each receiver gets, the
queue that sends it, and what a person sees of how it went.

- [Depending on the crate](#depending-on-the-crate)
- [Modules](#modules)
- [A webhook in YAML](#a-webhook-in-yaml)
- [What the service brings](#what-the-service-brings)
- [Checking it when the configuration loads](#checking-it-when-the-configuration-loads)
- [Starting the dispatcher](#starting-the-dispatcher)
- [Telling that something happened](#telling-that-something-happened)
- [The message and the body](#the-message-and-the-body)
- [Send test](#send-test)
- [Listing webhooks](#listing-webhooks)
- [Metrics and logs](#metrics-and-logs)
- [Secrets](#secrets)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, with the same tag for every crate.

```toml
webhooks-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
http-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
secrets-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
```

The request a webhook sends is `http-rs`'s, and its credentials come through `secrets-rs`. The
service also needs the same `metrics` version (0.25), or what the crate counts reaches no recorder.

---

## Modules

The crate reads a webhook, shapes a message for it, sends it and remembers how it went.

| Module | What it holds |
|---|---|
| `webhook` | `Webhook`, `WebhookRequest` and `ContentType`, with their load checks |
| `topic` | `Topic`, the trait a service implements for its own events and keys |
| `message` | `Message`, the body and headers it becomes, and the test message |
| `dispatcher` | `Dispatcher`, `Service` and `Job`: the queue, the worker, one send now |
| `delivery` | `Delivery` and `DeliveryLog`, the last 50 sends of each webhook |
| `listing` | `WebhookSummary` and `WebhookDetail`, what an API answers about a webhook |

The names a service uses most are re-exported at the crate root.

---

## A webhook in YAML

The keys below are the same in every service. Its own, such as `shop` here, sit beside them.

```yaml
webhooks:
  - name: notify-oncall
    description: The on-call channel              # optional
    enabled: true                                 # the default
    labels: {team: ops}                           # free-form, optional
    events: [order_failed]                        # at least one
    shop: madrid                                  # the service's own key
    credential: cred-oncall                       # optional
    timeout_seconds: 30                           # the default, for one attempt
    retry: {attempts: 4}                          # the default
    webhook:
      url: $credential.url
      content_type: json                          # json (default), form or text
      body: {text: "Order $event.order: $event.event"}
```

Under `webhook` go the keys of a request ([HTTP](http.md#the-request-in-yaml)) and three more:

- **`content_type`** says how the body is written: `json`, `form` (URL-encoded) or `text`.
- **`body`** is a template over `$event`. Left out, the message is sent as it is.
- **`wait`** follows what the request started ([HTTP](http.md#waiting-for-what-a-request-started)).
  The send only counts when its condition holds.

The method is `POST` unless `method` says another. `GET` and `HEAD` send no body, so a `body` with
one of them fails the load.

---

## What the service brings

One type that implements `Topic`: the keys only this service has, its events and their fields.

```rust
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orders {
    pub shop: String,
}

impl Topic for Orders {
    type Event = Event;      // enum Event { OrderPlaced, OrderFailed }, in snake_case
    type About = About;      // struct About { order: Option<u64> }, in the history
    type Shown = Shown;      // struct Shown { shop: String }, in the listing
    const FIELDS: &'static [&'static str] = &["shop"];
    const EVENT_FIELDS: &'static [&'static str] =
        &["event", "webhook", "description", "at", "url", "order"];

    fn about(message: &Message) -> About {
        About { order: message.get("order").and_then(Value::as_u64) }
    }

    fn shown(&self) -> Shown {
        Shown { shop: self.shop.clone() }
    }
}

pub type Webhook = webhooks_rs::Webhook<Orders>;
```

- **`FIELDS`** names the struct's keys. A key that is neither here nor shared fails the load.
- **`EVENT_FIELDS`** names what `$event.<field>` may read, so a typo in a body fails the load too.
- **`errors`** is optional: what is wrong with these keys, given the events the webhook wants.

The service's keys are in `webhook.topic`. The fields of `About` and `Shown` appear in the JSON beside
the crate's own, so a client sees one flat object.

---

## Checking it when the configuration loads

`errors` answers everything wrong with a webhook on its own, each message starting with its name.

```rust
for (id, webhook) in &webhooks {
    errors.extend(webhook.errors(id));
    for credential in webhook.credentials() {
        if !credentials.contains_key(credential) {
            errors.push(format!("Webhook '{id}' references unknown credential '{credential}'"));
        }
    }
}
```

What a webhook names elsewhere is the loader's to check: the crate does not know the other items.
`credentials` lists its own, the signature's and the client certificate's.

---

## Starting the dispatcher

A service has one `Dispatcher`. `Service` says how it presents itself to receivers and in metrics.

```rust
let dispatcher: Dispatcher<Orders> = Dispatcher::new(Service {
    user_agent: concat!("example/", env!("CARGO_PKG_VERSION")).to_string(),
    event_header: "X-Example-Event".to_string(),
    metrics_prefix: "example".to_string(),
});
dispatcher.start(secrets, http);             // once, inside the runtime
// ... at shutdown, after the work that makes events has ended:
let left = dispatcher.drain(Duration::from_secs(10)).await;
```

- The queue holds 1000 messages, those being sent included. Past that a new one is dropped, counted
  and logged, so a receiver that is down for hours cannot fill the memory.
- Eight messages are sent at once. One that is being retried keeps its place.
- The queue is in memory: a restart loses what `drain` could not send in time.

`dispatcher.engine()` lends the `http-rs` engine to a service that sends other requests. It keeps
tokens and rate limits by name, so those requests need names that no webhook has.

---

## Telling that something happened

`tell` queues one message for every webhook that wants it, and returns without waiting for a send.

```rust
dispatcher.tell(
    &config.webhooks,
    |webhook| webhook.tells(Event::OrderFailed) && webhook.topic.shop == order.shop,
    || order_message(Event::OrderFailed, &order),
);
```

The first closure decides who is told: `tells` is whether the webhook is enabled and lists the event,
and the rest is the service's own rule. The second writes the message, and only runs if someone wants
it. A queued message keeps the webhook as it was then, so a reload does not redirect it.

---

## The message and the body

A message is a JSON object that the service writes. The crate adds `webhook`, the receiving item's name.

| Field | Who reads it |
|---|---|
| `event` | The crate: the event header, the history and the metrics |
| `webhook` | The receiver: which item of the configuration sent this |
| Any other in `EVENT_FIELDS` | The templates and the receiver |

| `content_type` | `body` must be | Sent as |
|---|---|---|
| `json` | Anything | `application/json` |
| `form` | A mapping | `application/x-www-form-urlencoded`, nested values as JSON |
| `text` | A string | `text/plain; charset=utf-8` |

`rfc3339` writes a time the way these messages do: whole seconds, in UTC, with a `Z`.

---

## Send test

A person checks a webhook with one send, made now: no retries, no `wait`, and the outcome as the answer.

```rust
let own = Message::from_iter([("order".to_string(), Value::Null)]);
let job = Job::test(&id, &webhook, config.url.as_deref(), own);
let delivery = dispatcher.send_once(&*secrets, &*http, job).await;
```

The message has `event: test` and the fields every message has. `own` holds the service's, so that a
body template finds what it names. The outcome also goes to the history.

---

## Listing webhooks

The answers of an API's list and detail routes, with nothing in them that could be a secret.

```rust
pub type WebhookSummary = webhooks_rs::WebhookSummary<Event, Shown, About>;
pub type WebhookDetail = webhooks_rs::WebhookDetail<Event, Shown, About>;

let summary = webhook.summary(&id, has_token, dispatcher.log().last(&id));
let detail = WebhookDetail { summary, history: dispatcher.log().history(&id) };
```

`has_token` is whether the webhook's credential holds a `token`, which only the loader knows. Without
`auth`, that is what makes a request carry a bearer token, and the listing says so.

The types implement utoipa's `ToSchema`. The service's fields come as one part of an `allOf`, which
client generators read as the same flat object.

---

## Metrics and logs

Every message ends as one count and one log line, whatever became of it.

| Metric | Labels |
|---|---|
| `<prefix>_webhooks_total` | `webhook`, `event`, `outcome` (`success`, `error` or `dropped`) |
| `<prefix>_webhook_duration_seconds` | `webhook`; the time with its retries and its `wait` |

The log has `webhook sent` with the number of attempts, `webhook failed` with the error, and
`webhook queue full; message dropped`.

---

## Secrets

The address of a chat channel is often a secret itself, and the crate treats it as one.

- Only `url` may read `$credential`. A body, a header or a query that names it fails the load, so a
  message never carries a credential.
- A listing shows the scheme and host of the address, or `$credential.url` as it is written.
- Headers and query parameters are listed by name, never with their values.
- An error in the history or the log follows [the rules of http-rs](http.md#what-never-leaves-in-an-error).
