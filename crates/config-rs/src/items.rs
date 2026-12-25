use std::collections::HashMap;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::errors::ConfigErrors;
use crate::files::read_item_files;
use crate::yaml;

// The items of a configuration directory: everything in it but config.yaml.
//
// config.yaml at the root holds the server's settings, and every other *.yaml /
// *.yml file, at any depth, holds ITEMS under a typed top-level key:
//
//   # any/folder/any-name.yaml
//   credentials:
//     - name: cred-git
//       type: token
//       ...
//
// The top-level key says what an item is, never the folder: folders are for
// people and may nest as deep as they like. A file may hold several items, of
// several types. `name` is the item's identity: what other items reference and
// what the API answers with, so it becomes the key of the map and is not one of
// the item's own fields.
//
// Which sections exist, and what an item of each one looks like, is the
// service's: it passes the section names, and takes each section as a type of
// its own. Nothing is returned as an error until `finish`, so one load reports
// every problem of every file:
//
//   let mut items = Items::read(dir, &SECTIONS, "my-service")?;
//   let credentials: HashMap<String, Credential> = items.take("credentials", "credential");
//   let webhooks: HashMap<String, Webhook> = items.take("webhooks", "webhook");
//   items.finish()?;
pub struct Items {
    // By section name, in the order the files were read.
    entries: HashMap<&'static str, Vec<Entry>>,
    errors: Vec<String>,
}

// One item as found: which file, its name, and the rest of its keys.
struct Entry {
    file: String,
    name: String,
    body: Map<String, Value>,
}

impl Items {
    // Reads every item file under `dir`. `sections` are the top-level keys a
    // file may use; anything else is an unknown key, named with the keys that
    // are known. `service` is the reading program's name (see yaml::to_json).
    //
    // Only a directory that cannot be listed fails here. What is wrong inside
    // the files waits for `finish`.
    pub fn read(
        dir: &Path,
        sections: &'static [&'static str],
        service: &str,
    ) -> Result<Self, ConfigErrors> {
        let mut items = Self {
            entries: HashMap::new(),
            errors: Vec::new(),
        };
        for (file, text) in read_item_files(dir)? {
            match text {
                Ok(text) => items.read_file(&file, &text, sections, service),
                Err(e) => items.errors.push(e),
            }
        }
        Ok(items)
    }

    // Reads one item file, by section. YAML is read with the core-schema
    // reader, so `0644` stays a string.
    fn read_file(
        &mut self,
        file: &str,
        text: &str,
        sections: &'static [&'static str],
        service: &str,
    ) {
        let top = match yaml::to_json(text, service) {
            Ok(Value::Object(top)) => top,
            // An empty file is a file with nothing in it yet, not an error.
            Ok(Value::Null) => return,
            Ok(_) => {
                self.errors.push(format!(
                    "{file}: expected a mapping with one of: {}",
                    sections.join(", ")
                ));
                return;
            }
            Err(e) => {
                self.errors.push(format!("{file}: {e}"));
                return;
            }
        };
        for (key, value) in top {
            let Some(section) = sections.iter().find(|s| **s == key) else {
                self.errors.push(format!(
                    "{file}: unknown key '{key}' (expected one of: {})",
                    sections.join(", ")
                ));
                continue;
            };
            let items = match value {
                Value::Array(items) => items,
                Value::Null => continue,
                _ => {
                    self.errors
                        .push(format!("{file}: '{key}' must be a list of items"));
                    continue;
                }
            };
            for (i, item) in items.into_iter().enumerate() {
                let Value::Object(mut body) = item else {
                    self.errors
                        .push(format!("{file}: {key} item {} is not a mapping", i + 1));
                    continue;
                };
                let name = match body.remove("name") {
                    Some(Value::String(name)) if !name.trim().is_empty() => name,
                    _ => {
                        self.errors.push(format!(
                            "{file}: {key} item {} needs a 'name', its identity",
                            i + 1
                        ));
                        continue;
                    }
                };
                self.entries.entry(section).or_default().push(Entry {
                    file: file.to_string(),
                    name,
                    body,
                });
            }
        }
    }

    // One section's items, typed and keyed by name. `label` is what one of them
    // is called in an error ("credential 'x' is already defined in ...").
    //
    // A name defined twice is an error naming both files: which one wins would
    // otherwise depend on the order files are read. An item that does not fit
    // `T` (an unknown key, a missing one, a value of the wrong kind) is an
    // error naming its file and its name; the others are still read.
    pub fn take<T: DeserializeOwned>(&mut self, section: &str, label: &str) -> HashMap<String, T> {
        let mut out = HashMap::new();
        let mut seen: HashMap<String, String> = HashMap::new();
        for entry in self.entries.remove(section).unwrap_or_default() {
            if let Some(first) = seen.get(&entry.name) {
                self.errors.push(format!(
                    "{}: {label} '{}' is already defined in {first}",
                    entry.file, entry.name
                ));
                continue;
            }
            seen.insert(entry.name.clone(), entry.file.clone());
            match serde_json::from_value::<T>(Value::Object(entry.body)) {
                Ok(item) => {
                    out.insert(entry.name, item);
                }
                Err(e) => self
                    .errors
                    .push(format!("{}: {label} '{}': {e}", entry.file, entry.name)),
            }
        }
        out
    }

    // Every problem found so far, or none. Called once every section is taken
    // and before the references between items are checked: with an item missing
    // because of a typo, everything naming it would be reported too.
    //
    // `self` by value: finishing uses the items up, and the compiler refuses a
    // `take` after it.
    pub fn finish(self) -> Result<(), ConfigErrors> {
        ConfigErrors::check(self.errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SECTIONS: [&str; 2] = ["credentials", "webhooks"];

    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Credential {
        mode: String,
    }

    fn dir_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn items_are_found_by_their_key_whatever_the_folder() {
        let dir = dir_with(&[
            ("config.yaml", "server: {}\n"),
            ("empty.yaml", "# nothing yet\n"),
            ("team/a.yaml", "credentials:\n  - {name: one, mode: 0644}\n"),
            (
                "z.yml",
                "webhooks:\ncredentials:\n  - {name: two, mode: x}\n",
            ),
        ]);
        let mut items = Items::read(dir.path(), &SECTIONS, "svc").unwrap();
        let credentials: HashMap<String, Credential> = items.take("credentials", "credential");
        assert_eq!(credentials.len(), 2);
        assert_eq!(credentials["one"].mode, "0644");
        assert_eq!(credentials["two"].mode, "x");
        assert!(items.take::<Credential>("webhooks", "webhook").is_empty());
        items.finish().unwrap();
    }

    #[test]
    fn every_problem_of_every_file_is_reported_at_once() {
        let dir = dir_with(&[
            ("a b.yaml", ""),
            ("a.yaml", "credentials:\n  - {name: one, mode: x}\n"),
            (
                "b.yaml",
                "credentials:\n  - {name: one, mode: y}\n  - {name: bad, modE: z}\n  \
                 - {mode: z}\n  - {name: ' '}\n  - word\n",
            ),
            ("c.yaml", "sources: []\nwebhooks: {}\n"),
            ("d.yaml", "- a list\n"),
            ("e.yaml", "credentials: [\n"),
        ]);
        let mut items = Items::read(dir.path(), &SECTIONS, "svc").unwrap();
        let credentials: HashMap<String, Credential> = items.take("credentials", "credential");
        assert_eq!(credentials.len(), 1);

        let errors = items.finish().unwrap_err().errors;
        let expected = [
            "a b.yaml: rename it",
            "b.yaml: credentials item 3 needs a 'name', its identity",
            "b.yaml: credentials item 4 needs a 'name', its identity",
            "b.yaml: credentials item 5 is not a mapping",
            "c.yaml: unknown key 'sources' (expected one of: credentials, webhooks)",
            "c.yaml: 'webhooks' must be a list of items",
            "d.yaml: expected a mapping with one of: credentials, webhooks",
            "e.yaml: ",
            "b.yaml: credential 'one' is already defined in a.yaml",
            "b.yaml: credential 'bad': unknown field `modE`",
        ];
        assert_eq!(errors.len(), expected.len(), "{errors:#?}");
        for (error, start) in errors.iter().zip(expected) {
            assert!(error.starts_with(start), "{error}");
        }
    }
}
