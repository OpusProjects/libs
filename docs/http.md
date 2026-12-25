# HTTP

How a service uses the `http-rs` crate: a request described in the configuration, checked when it
loads, and sent with its authentication, signature, retries and transport.

- [Depending on the crate](#depending-on-the-crate)
- [Modules](#modules)
- [The request in YAML](#the-request-in-yaml)
- [Reading a block that holds a request](#reading-a-block-that-holds-a-request)
- [Checking it when the configuration loads](#checking-it-when-the-configuration-loads)
- [Sending](#sending)
- [Authentication](#authentication)
- [Signatures](#signatures)
- [Statuses and retries](#statuses-and-retries)
- [Waiting for what a request started](#waiting-for-what-a-request-started)
- [Transport](#transport)
- [Templates and conditions](#templates-and-conditions)
- [What never leaves in an error](#what-never-leaves-in-an-error)
- [Testing without a network](#testing-without-a-network)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, with the same tag for every crate.

```toml
http-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
secrets-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
```

Both lines name the same tag: the engine reads credentials through `secrets-rs`'s `SecretsPort`, and
two releases of a crate are two sets of types.

---

## Modules

The crate describes a request, checks it, builds it, and hands it to the one trait that sends it.

| Module | What it holds |
|---|---|
| `spec` | `HttpSpec` and its parts, `Retry`, `Wait`, `split`, and their load checks |
| `template` | The `$` templates (`Scope`, `Allowed`) and `Condition` |
| `engine` | `Engine`, `Call`, `Payload`, `Outcome`, `Credentials` |
| `port` | `HttpSenderPort` and the request and response it carries |
| `client` | `ReqwestSender`, the port over reqwest and rustls |

The names a service uses most are re-exported at the crate root: `http_rs::{Engine, HttpSpec,
HttpSenderPort, ReqwestSender, Credentials, Call, Payload, Scope}` and a few more.

---

## The request in YAML

`HttpSpec` is strict like every configuration struct: a key it does not know fails the load.

```yaml
url: https://api.example.com/hosts/$event.host    # templated
method: PUT                                       # left out: the block's default
headers: {X-Team: ops}                            # templated; never a secret
query: {dry: "false"}                             # templated, encoded, added to the URL
auth: bearer                                      # see Authentication
signature: {}                                     # see Signatures
success_status: [200-299]                         # the default
retry_on_status: [429, 500-599]                   # the default
follow_redirects: false                           # the default
tls:
  ca_file: /etc/ssl/internal-ca.pem
  client_credential: cred-mtls
  insecure_skip_verify: false
proxy: http://proxy.example.com:3128              # or none
rate_limit: {requests: 10, per_seconds: 1}
```

Only `url` is required. What the item around it adds is the service's: the credential it names, how
long one attempt may take, and a `Retry`.

---

## Reading a block that holds a request

A block that adds its own keys to a request reads both halves with `split`, each one strictly.

```rust
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Own {
    #[serde(default)]
    body: Option<serde_json::Value>,
}

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (http, own): (HttpSpec, Own) = http_rs::spec::split(deserializer)?;
        Ok(Self { http, body: own.body })
    }
}
```

The keys in `HTTP_FIELDS` go to `HttpSpec` and the rest to the block, so in the YAML they sit side by
side, and a key neither knows is still an error. serde's own `flatten` cannot do that: it does not
work together with `deny_unknown_fields`.

---

## Checking it when the configuration loads

`errors` answers everything wrong with a request as a list of messages, each naming its setting.

```rust
let fields: &[(&str, &[&str])] = &[("event", &["host", "state"])];
let contexts = Contexts {
    url: Allowed { roots: &["event", "credential"], fields },
    request: Allowed { roots: &["event"], fields },
};
let errors = block.http.errors("webhook", item.credential.is_some(), &contexts);
```

The first argument is the block's name, and every message starts with it (`webhook.url ...`).
`Contexts` says which names a template may use: `url` apart from everything else, because the address
alone may be a secret read from the credential.

`Wait::errors`, `timeout_errors` and `retry_errors` do the same for what sits around the request. A
problem found here fails the push that made it, not a send in the night.

---

## Sending

One `Engine` sends for the whole service, since it keeps the bought tokens and counts the rate limits.

```rust
let engine = Engine::new(concat!("example/", env!("CARGO_PKG_VERSION")));
let http = ReqwestSender::new();

let credentials = Credentials::resolve(&*secrets, item.credential.as_ref(), &spec).await?;
let call = Call {
    item: "notify",
    spec: &spec,
    credentials: &credentials,
    timeout: Duration::from_secs(30),
    retry: Retry::default(),
};
let outcome = engine.send(&http, &call, &scope, &payload).await;
```

- **`Engine::new`** takes the `User-Agent` of every request.
- **`Call::item`** is the name that tokens and rate limits are kept under. Items that share an engine
  need different names, or one would send the other's token.
- **`Payload`** is what the service decides: the method, the body with its media type, and headers of
  its own. A header the spec sets with the same name wins.
- **`Outcome`** says how it ended: whether it counts, how many attempts, the last status, the error and
  the answer. `parse_body` reads the answer as JSON.

`engine.build` stops one step earlier and returns the request without sending it. With `oauth2` or
`login` it still buys the token the request would carry.

---

## Authentication

One word, or a mapping with a `type`. Left out, it is a bearer token when the credential has a `token`.

| `auth` | Sends | Reads from the credential |
|---|---|---|
| `none` | Nothing | Nothing |
| `bearer` | `Authorization: Bearer <token>` | `token` |
| `basic` | `Authorization: Basic ...` | `username`, `password` (may be empty) |
| `{type: header, name: X-API-Key}` | The token in that header | `token` |
| `{type: query, name: api_key}` | The token as that query parameter | `token` |
| `{type: oauth2, token_url: ...}` | A token bought with the client credentials | `client_id`, `client_secret` |
| `{type: login, url: ..., token: ...}` | A token that a login call answered | Whatever its body names |

```yaml
auth:
  type: oauth2
  token_url: https://idp.example.com/oauth2/token
  scopes: [read, write]
  audience: https://api.example.com               # optional
  client_auth: basic                              # basic (default) or body
```

```yaml
auth:
  type: login
  url: https://api.example.com/auth
  method: POST                                    # the default
  body: {user: $credential.username, password: $credential.password}
  token: $response.jwt                            # or $headers.x-auth-token
  header: Authorization                           # the default
  prefix: "Bearer "                               # the default
  ttl_seconds: 300                                # the default
```

A bought token is kept until shortly before it expires. When a receiver answers it with a 401, the
engine buys another one and sends the request again, once.

---

## Signatures

An HMAC of the body, in a header, for receivers that check who sent it.

```yaml
signature:
  credential: cred-signing                        # default: the item's credential
  field: secret                                   # the default
  algorithm: sha256                               # sha256 (default) or sha512
  encoding: hex                                   # hex (default) or base64
  header: X-Hub-Signature-256                     # the default
  prefix: "sha256="                               # default: after the algorithm
  timestamp_header: X-Timestamp                   # optional
```

With `timestamp_header`, what is signed is `<unix seconds>.<body>` and the seconds travel in that
header, so a receiver can refuse an old message sent again.

---

## Statuses and retries

Two lists of statuses decide what an answer means, and `Retry` decides how many times to ask.

`success_status` and `retry_on_status` take numbers, ranges (`"200-299"`) and classes (`2xx`). An
answer in neither list is final: a 404 does not fix itself.

| `retry` | Default | Meaning |
|---|---|---|
| `attempts` | 4 | How many times in all, the first included (at most 11) |
| `backoff` | `exponential` | `exponential` doubles the wait each time, `fixed` does not |
| `initial_delay_seconds` | 1 | The wait before the second attempt |
| `max_delay_seconds` | 60 | The longest wait (at most 3600) |

A `Retry-After` in seconds is honoured within `max_delay_seconds`. No answer at all (refused, timed
out, TLS) is tried again too. A request that cannot be built is not: a credential without the field
`auth` reads will not have it a second later.

---

## Waiting for what a request started

`engine.wait` follows a job that a request started, by asking an address until a condition holds.

```yaml
wait:
  url: https://jobs.example.com$response.url
  method: GET                                     # the default
  until: $poll.status == successful
  fail_if: $poll.status in [failed, canceled]     # optional
  interval_seconds: 10                            # the default
  timeout_seconds: 3600                           # the default, at most a day
```

`$response` is what the request answered, `$poll` what the address answers now. A poll authenticates
as the request did. One that fails is tried again until the time is up.

---

## Transport

How a request travels: certificates, proxy, redirects and how often.

- **`tls.ca_file`** trusts that PEM bundle in place of the system's certificates.
- **`tls.client_credential`** names a credential whose `cert` and `key` hold a client certificate.
- **`tls.insecure_skip_verify`** accepts any certificate; it is refused together with `ca_file`.
- **`proxy`** is an `http://`, `https://` or `socks5://` URL, or `none` to ignore the environment's.
- **`follow_redirects`** is off: a redirect would send the body and the credentials somewhere else.
- **`rate_limit`** spaces every request of the item, retries and polls included.

`ReqwestSender` keeps one client per distinct transport, so connections are reused. It keeps the first
mebibyte of an answer.

---

## Templates and conditions

A `$` names a value: `$event.host` writes one, and a string that is only that keeps its JSON type.

| Written | Read as |
|---|---|
| `$event` | The whole value; alone in a string, it stays an object |
| `$event.host`, `$event.files.0` | One field, one item of a list |
| `${event.host}x` | The braces end the name where text follows |
| `$$` | A literal `$` |
| `costs $5` | Text: a `$` that starts no name is not a template |

A missing value writes nothing into text, and is null alone. Keys are not templates.

A `Condition` compares a value as text: `$poll.status == done`, `!=`, `in [a, b]` and `not in [a, b]`.
An empty value in a list is refused when it is read, because it is a mistake more often than a wish.
A service can use `Condition` for its own filters.

---

## What never leaves in an error

A request carries secrets in its headers, its body and sometimes its address, and no error shows them.

- An error from the network says what happened (`could not connect: ...`) without the address.
- A load error about a URL shows its scheme and host only; `origin` does the same for a listing.
- A missing credential is named with the field it lacks, never with a value.
- An answer that did not count is quoted, up to 300 characters: it is the receiver's text, not ours.

`OutboundRequest` and `Credentials` hold the real values, so a service must not log them.

---

## Testing without a network

A service's tests replace `ReqwestSender` with their own `HttpSenderPort` and read what was sent.

```rust
struct Recorder(Mutex<Vec<OutboundRequest>>);

impl HttpSenderPort for Recorder {
    fn send(&self, request: OutboundRequest) -> SendFuture<'_> {
        self.0.lock().unwrap().push(request);
        Box::pin(async { Ok(OutboundResponse { status: 200, ..Default::default() }) })
    }
}
```

The request arrives whole: its URL, headers, body and transport. The engine reads tokio's clock, so a
test with `tokio::time::pause` checks retries and rate limits without waiting for them.
