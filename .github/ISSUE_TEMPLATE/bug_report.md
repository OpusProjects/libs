---
name: Bug report
about: Report something that isn't working as expected
title: ''
labels: bug
assignees: ''
---

## What happened

A clear description of the bug, and what you expected instead.

## Steps to reproduce

1.
2.
3.

## Environment

- The crate (`secrets-rs`, `auth-rs`, `web-rs`, `config-rs`, `git-rs`, `http-rs`, `webhooks-rs`, `logs-rs`, `connectors-rs`, `projects-rs`, `metrics-rs`, `ssh-rs`, `cron-rs`, `rrule-rs`, `redact-rs`, `postgres-rs` or `ascender-rs`):
- libs version (the tag a service pins, e.g. `v0.1.0`, or a commit SHA):
- The service and its version:
- Relevant config (redact secrets — the credential items, `server.ui.ldap`, ...):

## Logs

Paste relevant log lines from the service (run it with `RUST_LOG=debug` for
more detail). For a failed request, include its request id.

```
```
