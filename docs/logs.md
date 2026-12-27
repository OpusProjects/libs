# Logs

How a service uses the `logs-rs` crate: starting the log, choosing its format, and what a log
collector reads.

- [Depending on the crate](#depending-on-the-crate)
- [Starting the log](#starting-the-log)
- [The variables](#the-variables)
- [Text and JSON](#text-and-json)
- [Sending the log to Loki](#sending-the-log-to-loki)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
logs-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.6.0" }
```

The service keeps `tracing` as its own dependency, for the macros that write each event. It no longer
needs `tracing-subscriber`.

---

## Starting the log

A service calls `init` once in `main`, before it reads its configuration.

```rust
if let Err(e) = logs_rs::init() {
    eprintln!("{e}");
    std::process::exit(1);
}
```

An error means that `LOG_FORMAT` has a value it does not know, or that a log was already started. There
is no log to write it to, so the service prints it and ends.

---

## The variables

Two environment variables decide what comes out on the standard output.

| Variable | Default | What it does |
|---|---|---|
| `RUST_LOG` | `info` | How much is logged, in the syntax of `EnvFilter`, such as `debug` or `warn,audit=info` |
| `LOG_FORMAT` | `text` | `text` or `json`. Empty counts as not set, and anything else is an error |
| `NO_COLOR` | Not set | With any value, no colors in a terminal either |

They are not keys of the configuration because the log starts before it is read. That way a mistake in a
configuration file is logged in the chosen format too.

---

## Text and JSON

The same event in both formats, here inside a request.

```text
2026-12-27T02:04:04.526Z  INFO request{request_id="req-7"}: my_service: Item changed host="web01" item=54
```

```json
{"timestamp":"2026-12-27T02:04:04.526Z","level":"INFO","message":"Item changed","host":"web01","item":54,"target":"my_service","span":{"request_id":"req-7","name":"request"}}
```

- **The fields of an event are at the top level**, beside the message, so a search names them directly
- **`span` is what the event happened in**, such as the request, with its fields
- **Text has colors only in a terminal.** In a container there is none, so no color codes reach the collector

An event should not name a field `timestamp`, `level`, `target` or `span`: in JSON the object would have
the name twice.

---

## Sending the log to Loki

The service only writes to its standard output. A collector reads it from the container and sends it on.

With Grafana Alloy, this follows every container of a Docker host. It looks for new ones once a minute.

```alloy
discovery.docker "local" {
  host = "unix:///var/run/docker.sock"
}

discovery.relabel "names" {
  targets = discovery.docker.local.targets
  rule {
    source_labels = ["__meta_docker_container_name"]
    regex         = "/(.*)"
    target_label  = "container"
  }
}

loki.source.docker "local" {
  host       = "unix:///var/run/docker.sock"
  targets    = discovery.relabel.names.output
  forward_to = [loki.write.default.receiver]
}

loki.write "default" {
  endpoint { url = "http://loki:3100/loki/api/v1/push" }
}
```

With `LOG_FORMAT=json`, a query then filters by any field:

```logql
{container="my-service"} | json | host="web01"
```

Leave the fields inside the line. Making a label of each host or request gives Loki too many streams.
