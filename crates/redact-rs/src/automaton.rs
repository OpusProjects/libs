use std::collections::VecDeque;

// The search for many values at once, one byte at a time (Aho-Corasick).
//
// All the values are written into one tree, where a path from the root spells
// the start of a value. Reading a byte moves one step down the tree. When there
// is no such step, the `fallback` of a node says where to go on: at the longest
// end of what was read that is also the start of some value. So no byte is read
// twice, however many values there are.
//
// Written by hand, and not the `aho-corasick` crate, for one number: how many
// of the last bytes may still become a value (`open`). A stream has to hold
// back exactly those, and that crate does not tell it.
pub struct Automaton {
    // The first node is the root: nothing of any value has been read.
    nodes: Vec<Node>,
}

// A place in the tree: its index in `nodes`.
pub type Place = usize;

pub const ROOT: Place = 0;

#[derive(Default)]
struct Node {
    // The steps down, by the byte that takes them. A node has few of them, so a
    // short list is quicker to search, and much smaller, than a table of 256.
    steps: Vec<(u8, Place)>,
    fallback: Place,
    // How many bytes the path from the root to here has.
    depth: usize,
    // How long the longest value is that ends here, 0 when none does.
    ends: usize,
}

impl Node {
    fn step(&self, byte: u8) -> Option<Place> {
        self.steps
            .iter()
            .find(|(by, _)| *by == byte)
            .map(|(_, to)| *to)
    }
}

impl Automaton {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut automaton = Self {
            nodes: vec![Node::default()],
        };
        for value in values {
            automaton.add(value.as_bytes());
        }
        automaton.link();
        automaton
    }

    // Writes one value into the tree, sharing the start it has in common with
    // the values that are already there.
    fn add(&mut self, value: &[u8]) {
        let mut at = ROOT;
        for &byte in value {
            at = match self.nodes[at].step(byte) {
                Some(next) => next,
                None => {
                    let next = self.nodes.len();
                    let depth = self.nodes[at].depth + 1;
                    self.nodes[at].steps.push((byte, next));
                    self.nodes.push(Node {
                        depth,
                        ..Node::default()
                    });
                    next
                }
            };
        }
        self.nodes[at].ends = value.len();
    }

    // Finds the fallback of every node, level by level: the one of a node
    // follows from the one of the node above it, which has to be known first.
    fn link(&mut self) {
        let mut waiting = VecDeque::from([ROOT]);
        while let Some(at) = waiting.pop_front() {
            for (byte, next) in self.nodes[at].steps.clone() {
                // Below the root, what falls back is the path without its first
                // byte, and of a path of one byte nothing is left.
                let fallback = match at {
                    ROOT => ROOT,
                    _ => self.next(self.nodes[at].fallback, byte),
                };
                self.nodes[next].fallback = fallback;
                // A shorter value can end where a longer one is still going on:
                // "word" inside "passwords".
                self.nodes[next].ends = self.nodes[next].ends.max(self.nodes[fallback].ends);
                waiting.push_back(next);
            }
        }
    }

    // Where reading this byte leads.
    pub fn next(&self, mut at: Place, byte: u8) -> Place {
        loop {
            match self.nodes[at].step(byte) {
                Some(next) => return next,
                None if at == ROOT => return ROOT,
                None => at = self.nodes[at].fallback,
            }
        }
    }

    // How many of the last bytes are the start of some value: the ones whose
    // end is not known yet.
    pub fn open(&self, at: Place) -> usize {
        self.nodes[at].depth
    }

    // How many of the last bytes are a whole value, the longest that ends here.
    pub fn ends(&self, at: Place) -> usize {
        self.nodes[at].ends
    }
}
