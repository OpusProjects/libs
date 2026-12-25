# Security Policy

## Supported versions

Only the latest release line receives security fixes.

| Version | Supported |
|---|---|
| 0.x (latest release) | Yes |
| older tags | No |

## Reporting a vulnerability

Please **do not open a public issue** for security problems.

Use GitHub's private vulnerability reporting instead:
[Report a vulnerability](https://github.com/OpusProjects/libs/security/advisories/new)
— it opens a private thread with the maintainers.

Include what you can: affected crate or module, the service and version you saw
it in, reproduction steps, and impact. You should hear back within a week. Once
a fix ships, the advisory is published and credited unless you prefer otherwise.

## Scope notes

- This repository is code that several services share: a vulnerability here is one in each of
  them. A fix is released here first, then each service moves to the new tag; the advisory names
  the service versions that carry it.
- **Secrets are never stored.** A credential names where its values live
  (environment variables, a JSON file, a Vault KV v2 path); they are read when
  a service asks. Environment and file credentials are read on every use; a
  value read from Vault is held in memory for the Vault credential's
  `cache_ttl_seconds` (default 60), which is also how long a rotation takes to
  be seen.
- **Vault access is read-only:** KV v2 `GET` requests only, logged in with a
  token from an environment variable or with Kubernetes auth. Give the token or
  role a policy that can read exactly the paths the credentials name.
- **LDAP sign-in** refuses an empty password before contacting the directory
  (an unauthenticated bind would otherwise succeed) and escapes the typed
  username in the search filter (RFC 4515). The services refuse a plain
  `ldap://` URL without StartTLS when they load their configuration, since it
  would send every password in the clear.
- The directory only says who someone is; **access comes from the service's
  rules**, and a person no rule names is refused even with a correct password.
- The login throttle refuses an account after 5 failed passwords in 15 minutes
  without asking the directory, well under any sensible directory lockout, and
  answers every failure after the same delay, so timing does not reveal which
  usernames exist. It is per process and in memory.
- **Every error has the same shape** (`{"error": "..."}`), and a refusal says what to fix without
  saying more than the caller may know: an unknown key and a wrong key read the same.
- **The web UI is gated** when API keys exist: a page load without a live session is sent to the
  sign-in form before the app loads. The app's own script and style files are not secrets and are
  served without one.
- **A miss under `/api`, `/swagger-ui` or `/api-docs` is always the API's JSON 404**, never the app's
  page, so a client cannot mistake an HTML page for an answer; the UI's files are read-only.
- **Audit events** name who acted (the API key's label), what they did and how it ended, with the
  request id that joins them to the access log.
- **The configuration folder over HTTP** is off unless a service enables it, and only an admin may use it,
  reads included. A reload that would leave a protected API with no keys is refused, and a revoked key's
  browser sessions end with it.
- **Credentials never reach a command line.** A token or a username and password travel as an
  `http.extraHeader` set through `GIT_CONFIG_*` environment variables, and an SSH key path through
  `GIT_SSH_COMMAND`, because a process's arguments are readable by every user in `/proc`.
- **Credentials written into an address** (`https://user:token@host/...`) are removed from every
  error before it is returned, so they do not reach a log or an API response. The address itself
  is still on git's command line while it runs: prefer a credential over writing one into the
  address.
- **An outbound request never shows its secrets.** A network error is reported without the address,
  a listing shows an address as scheme and host only, and a missing credential is named with the
  field it lacks. Redirects are not followed unless the configuration says so, because the body and
  the credentials would go wherever the receiver points.
- **Git never prompts.** `GIT_TERMINAL_PROMPT=0` is set on every run: a missing credential fails
  instead of hanging on a prompt nobody will answer.
- **A commit id is checked before it reaches a command line**: four to sixty-four hexadecimal
  characters, so a value from a request cannot become an option or a ref expression.
- Dropping a running operation kills its git process, so a caller's timeout really ends it.
