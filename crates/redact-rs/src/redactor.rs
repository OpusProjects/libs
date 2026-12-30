use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use crate::automaton::{Automaton, Place, ROOT};

// What stands where a secret was.
pub const MASK: &str = "***";

// The fewest characters a value can have. A shorter one is found in ordinary
// words: hiding it would make the text unreadable, and the holes in the words
// would tell what it is.
pub const SHORTEST: usize = 4;

// Hides the secret values it was given, wherever they appear in a text.
//
//   let redactor = Redactor::new(credential.values())?;
//   warn!("the script said: {}", redactor.text(&stderr));
//
// Every byte that belongs to some value is hidden, and what is hidden without a
// gap becomes one `***`. So the order of the values does not matter: of two
// that overlap neither leaves a piece, and one that contains another is hidden
// whole.
//
// Copies are cheap: they share the one search.
#[derive(Clone)]
pub struct Redactor {
    search: Arc<Automaton>,
}

// A value is too short to hide. Which one is not said: the error goes to a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooShort;

impl fmt::Display for TooShort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a secret value is too short to be hidden: it needs at least {SHORTEST} characters"
        )
    }
}

impl std::error::Error for TooShort {}

// Whether a piece of a value is long enough to be looked for on its own. The
// whitespace around it does not count: programs print it with or without.
fn long_enough(value: &str) -> bool {
    value.trim().chars().count() >= SHORTEST
}

impl Redactor {
    // The values to hide. An empty one is ignored, since an optional field that
    // was left out is no secret. One that is too short is an error, because the
    // caller would otherwise believe it hidden.
    //
    // A value is looked for as it is, without the whitespace around it (a file
    // ends with a line break that nobody prints), and line by line, as a
    // private key appears in a log that puts something before each line. Lines
    // that are too short are only hidden as part of the whole.
    pub fn new<V: AsRef<str>>(values: impl IntoIterator<Item = V>) -> Result<Self, TooShort> {
        let values: Vec<V> = values.into_iter().collect();
        Self::hiding(values.iter().map(AsRef::as_ref).collect())
    }

    // The same with the type of the values settled: a generic function is
    // compiled once for each type it is used with, so little stays in it.
    fn hiding(mut values: Vec<&str>) -> Result<Self, TooShort> {
        values.retain(|value| !value.is_empty());
        if !values.iter().all(|value| long_enough(value)) {
            return Err(TooShort);
        }
        let pieces = values.iter().flat_map(|value| {
            [*value, value.trim()]
                .into_iter()
                .chain(value.lines().map(str::trim))
                .filter(|piece| long_enough(piece))
        });
        Ok(Self {
            search: Arc::new(Automaton::new(pieces)),
        })
    }

    // The text with `***` in place of every value.
    pub fn text(&self, text: &str) -> String {
        let mut stream = self.stream();
        let mut shown = stream.push(text.as_bytes());
        shown.extend(stream.finish());
        // A value is text too, and in UTF-8 one text is only found inside
        // another at the start of a character: no character was cut.
        String::from_utf8(shown).expect("whole characters were hidden, and the rest is unchanged")
    }

    // The same for output that arrives in pieces. Each output needs a stream of
    // its own: stdout and stderr, for example, are two.
    pub fn stream(&self) -> Stream {
        Stream {
            search: Arc::clone(&self.search),
            at: ROOT,
            held: VecDeque::new(),
            hiding: false,
        }
    }
}

// Never the values, not even how many there are.
impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor").finish_non_exhaustive()
    }
}

// Hides values in bytes that arrive in pieces, cut anywhere: a value that is
// split over several of them is hidden like any other.
//
//   let mut stream = redactor.stream();
//   while let Some(piece) = output.next().await {
//       show(stream.push(&piece));
//   }
//   show(stream.finish());
//
// It works on bytes, so a piece may end in the middle of a character, and
// output that is not UTF-8 passes unchanged.
pub struct Stream {
    search: Arc<Automaton>,
    at: Place,
    // The last bytes read, which are not decided yet, and whether each one is
    // known to belong to a value. Never more than the longest value has.
    held: VecDeque<(u8, bool)>,
    // The last byte that was decided was hidden: its `***` is out, and serves
    // for the hidden bytes that follow it too.
    hiding: bool,
}

impl Stream {
    // Takes the next piece and gives what can be shown by now. Only an end that
    // may be the start of a value is kept for later, so a line or a question
    // that waits for an answer is seen at once.
    pub fn push(&mut self, piece: &[u8]) -> Vec<u8> {
        let mut shown = Vec::with_capacity(piece.len());
        for &byte in piece {
            self.at = self.search.next(self.at, byte);
            self.held.push_back((byte, false));
            // The bytes of a value that ends here. The first ones may be gone
            // already: hidden, as part of another value.
            let ends = self.search.ends(self.at);
            for (_, secret) in self.held.iter_mut().rev().take(ends) {
                *secret = true;
            }
            self.decide(self.search.open(self.at), &mut shown);
        }
        shown
    }

    // The output ended: what was held back is no value after all, and is shown.
    //
    // It takes the stream itself (`self`, not `&mut self`), so the compiler
    // refuses a `push` after it.
    pub fn finish(mut self) -> Vec<u8> {
        let mut shown = Vec::new();
        self.decide(0, &mut shown);
        shown
    }

    // Lets go of the bytes at the front whose fate is known: those of a value,
    // and those before the last `open`, which no value can reach any more.
    fn decide(&mut self, open: usize, shown: &mut Vec<u8>) {
        while let Some(&(byte, secret)) = self.held.front() {
            if secret {
                if !self.hiding {
                    shown.extend_from_slice(MASK.as_bytes());
                }
            } else if self.held.len() > open {
                shown.push(byte);
            } else {
                return;
            }
            self.hiding = secret;
            self.held.pop_front();
        }
    }
}

// Never what it holds back: that may be the start of a value.
impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stream").finish_non_exhaustive()
    }
}
