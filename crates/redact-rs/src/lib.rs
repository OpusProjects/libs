// redact-rs: keeping secrets out of what a program prints.
//
// A script, a remote command or a library says what it was doing, and that can
// be a header, a command line or an address with the secret in it. This crate
// takes the secrets out before the text reaches a log, a page or a person:
//
// - `redactor`: Redactor, which knows the secret values and hides them in a
//   text, and Stream, which does the same for output that arrives in pieces
// - `address`: the login written into an address (`https://user:pass@host`),
//   which can be found without knowing its value
// - `automaton`: the search behind the first one, private to the crate
//
// A value that the program changed first (encoded in Base64, for example)
// can't be recognized. Hiding is the last line of defence: the first is that a
// secret never gets to where it could be printed.

pub mod address;
mod automaton;
pub mod redactor;

pub use address::{redact_userinfo, without_userinfo};
pub use redactor::{MASK, Redactor, SHORTEST, Stream, TooShort};
