# Redact

How a service uses the `redact-rs` crate: hiding secret values in a text, in output that arrives in pieces, and
in the addresses that somebody wrote with a login inside, so that none of them reaches a log or a page.

- [Depending on the crate](#depending-on-the-crate)
- [A text](#a-text)
- [Which values are looked for](#which-values-are-looked-for)
- [Output in pieces](#output-in-pieces)
- [Addresses with a login](#addresses-with-a-login)
- [What it cannot do](#what-it-cannot-do)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
redact-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.8.0" }
```

It depends on nothing, neither on the other crates here nor on any other.

---

## A text

A `Redactor` is built once with the secret values, and hides them in as many texts as needed.

```rust
use redact_rs::Redactor;

let redactor = Redactor::new(credential.values())?;
tracing::warn!("the script said: {}", redactor.text(&stderr));
```

Every byte that belongs to a value is hidden, and what is hidden without a gap becomes one `***`. So the order of the
values does not matter: a value that contains another is hidden whole, and two that overlap leave nothing between them.

A copy of a `Redactor` is cheap, and its `Debug` never shows a value.

---

## Which values are looked for

Each value is looked for as it is, without the whitespace around it, and line by line.

| Value | What happens |
|---|---|
| Empty | Ignored: an optional field that was left out is no secret |
| Fewer than 4 characters | `Redactor::new` answers `TooShort`, which does not say the value |
| One line | Hidden with and without the whitespace around it, such as the line break at the end of a file |
| Several lines, as a private key | Hidden whole, and also each line of 4 or more characters, without its whitespace |

A short value is an error and not a silence, because it would be found in ordinary words and the caller would believe
it hidden. The whitespace around a value does not count. A service that prefers to leave the short ones out filters
them first, with `SHORTEST`.

---

## Output in pieces

A `Stream` hides values in output that is shown while it arrives, wherever the pieces are cut.

```rust
let mut stream = redactor.stream();
while let Some(piece) = output.recv().await {
    show(stream.push(&piece));
}
show(stream.finish());
```

- **A value that is split over any number of pieces** never comes out, not even its first bytes
- **Nothing waits longer than needed**: only an end that may be the start of a value is held back
- **`finish` gives what was held back**, once it is known that no value follows: do not forget it
- **It works on bytes**: a piece may end in the middle of a character, and broken UTF-8 passes unchanged

Together, the pieces are exactly what `text` gives for the whole output. Each output needs a stream of its own:
the standard output and the error output of a program are two, and each keeps its own unfinished end.

---

## Addresses with a login

Two functions take out the login of an address by its place, so they need no values.

| Function | What it does |
|---|---|
| `without_userinfo(url)` | `https://bot:token@host/x` becomes `https://host/x` |
| `redact_userinfo(text)` | The same for every address in a text, such as an error that quotes a command line |

They also work when the login is too short for a `Redactor`, or when nobody knows that the address has one.

---

## What it cannot do

Hiding is the last line of defence, and a program that prints a secret in another form gets past it.

- **A value that was changed first**, in Base64 or in a URL, is not recognized. Give that form as one more value
- **Output that was cut before it got here** can start or end with a part of a value. Hide first, and cut after
- **A key whose lines are cut elsewhere** than in the value is only hidden where a whole line appears
