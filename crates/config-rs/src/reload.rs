use std::collections::HashMap;

use serde::Serialize;
use utoipa::ToSchema;

// The report of a reload: what changed, and what waits for a restart.
//
// What a reload can and cannot do is a property of WHERE each setting is read.
// Anything a service reads per request can be swapped under the running
// process, because the next reader simply reads the new value. Anything
// consumed once, at construction (the bound socket, a database connection),
// cannot, because the thing it built is already running. Which setting is which
// is the service's to say; naming what differs, the same way in every service,
// is what is here.

// What changed in one section of the configuration, by item name. A service's
// report has one of these per section it reloads.
//
// It is also what the config API answers with, so it serializes as it is: an
// empty list is left out, and the OpenAPI document knows it as `DeltaInfo`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = DeltaInfo)]
pub struct SectionDelta {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
}

impl SectionDelta {
    // Compares two versions of a section. `T: PartialEq` is all it asks of an
    // item: that two of them can be told apart. Sorted, so the same change
    // always reads the same way.
    pub fn between<T: PartialEq>(old: &HashMap<String, T>, new: &HashMap<String, T>) -> Self {
        let mut delta = Self::default();
        for (id, value) in new {
            match old.get(id) {
                None => delta.added.push(id.clone()),
                Some(previous) if previous != value => delta.changed.push(id.clone()),
                Some(_) => {}
            }
        }
        for id in old.keys() {
            if !new.contains_key(id) {
                delta.removed.push(id.clone());
            }
        }
        delta.added.sort();
        delta.removed.sort();
        delta.changed.sort();
        delta
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    pub fn total(&self) -> usize {
        self.added.len() + self.removed.len() + self.changed.len()
    }
}

// The names of what differs, out of a list of "this setting: does it differ?".
// The names are the keys as they are written in config.yaml, so an answer can
// be pasted into a search:
//
//   changed_keys([
//       ("server.host", self.host != other.host),
//       ("server.port", self.port != other.port),
//   ])
//
// A service uses it twice: for the sections and settings a reload applied, and
// for the ones that need a restart. In the order given; a caller that wants
// them sorted sorts them.
//
// `impl IntoIterator` takes an array, a Vec or an iterator alike.
pub fn changed_keys<'a>(settings: impl IntoIterator<Item = (&'a str, bool)>) -> Vec<String> {
    settings
        .into_iter()
        .filter(|(_, differs)| *differs)
        .map(|(key, _)| key.to_string())
        .collect()
}

// Whether a configuration differs from what the process is running.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Pending {
    // Anything at all would change with a reload
    pub changed: bool,
    // config.yaml keys that differ and that no reload can adopt
    pub restart_required: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delta_names_what_arrived_left_and_changed() {
        let old: HashMap<String, u8> = [("a".into(), 1), ("b".into(), 2)].into_iter().collect();
        let new: HashMap<String, u8> = [("b".into(), 9), ("c".into(), 3)].into_iter().collect();

        let delta = SectionDelta::between(&old, &new);

        assert_eq!(delta.added, ["c"]);
        assert_eq!(delta.removed, ["a"]);
        assert_eq!(delta.changed, ["b"]);
        assert_eq!(delta.total(), 3);
        assert!(!delta.is_empty());
    }

    #[test]
    fn an_identical_section_is_an_empty_delta() {
        let map: HashMap<String, u8> = [("a".into(), 1)].into_iter().collect();
        let delta = SectionDelta::between(&map, &map);
        assert!(delta.is_empty());
        assert_eq!(serde_json::to_string(&delta).unwrap(), "{}");
    }

    #[test]
    fn only_the_keys_that_differ_are_named_in_order() {
        assert_eq!(
            changed_keys([("b", true), ("same", false), ("a", true)]),
            ["b", "a"]
        );
    }
}
