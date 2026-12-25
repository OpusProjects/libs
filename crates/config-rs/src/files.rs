// Which files make up a configuration directory: the rule both the loader and
// the config API apply, so a file the API cannot name cannot be part of the
// configuration either.

use std::fs;
use std::path::Path;

use serde::de::DeserializeOwned;

use crate::errors::ConfigErrors;
use crate::yaml;

// The one file a configuration cannot start without; every other file is an
// item file that is there or not.
pub const REQUIRED_CONFIG_FILE: &str = "config.yaml";

// Whether a path, relative to the configuration directory, can be a
// configuration file: segments of letters, digits, `-`, `_` and `.`, none
// hidden, ending in .yaml or .yml. The same rule the loader applies to what
// it finds and the config API applies to what it is asked to write, so a file
// the API cannot name cannot be part of the configuration either.
pub fn is_config_path(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    path.len() <= 512
        && segments.len() <= 16
        && segments.iter().all(|s| is_safe_id(s))
        && (path.ends_with(".yaml") || path.ends_with(".yml"))
}

// Every configuration file under `dir`, as relative paths with `/`, sorted:
// the same directory always loads in the same order. Hidden entries are
// skipped (the config API's staging directories, the migration's backup,
// editor swap files, .git).
//
// Symlinks ARE followed: a Kubernetes ConfigMap mount is nothing but links
// into a hidden `..data` folder, and skipping them would load an empty
// configuration. The directory is the admins' to write either way; the depth
// cap is what keeps a link loop from walking forever.
pub fn config_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    walk(dir, "", 0, &mut out)?;
    out.sort();
    Ok(out)
}

const MAX_CONFIG_DEPTH: usize = 16;

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) -> Result<(), String> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(format!(
            "{}: folders nested more than {MAX_CONFIG_DEPTH} deep (a symlink loop?)",
            dir.display()
        ));
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && prefix.is_empty() => {
            return Ok(());
        }
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let rel = format!("{prefix}{name}");
        // metadata, not file_type: it follows a link to what it points at.
        let Ok(meta) = fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            walk(&entry.path(), &format!("{rel}/"), depth + 1, out)?;
        } else if meta.is_file() && (name.ends_with(".yaml") || name.ends_with(".yml")) {
            out.push(rel);
        }
    }
    Ok(())
}

// An identity that is also safe as a path segment and in a URL: letters,
// digits, `-`, `_` and `.`, not starting with a dot. Item names are held to
// it because they appear in both (`/api/v1/sources/{id}`, the migration's
// `<section>/<name>.yaml`), and configuration paths are made of it.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

// config.yaml, into the service's own struct for it. The one file that must be
// there: without the server's settings there is nothing to start. The error
// names the file, as every other error of a load does.
pub fn read_config_yaml<T: DeserializeOwned>(dir: &Path) -> Result<T, ConfigErrors> {
    yaml::read_typed(&dir.join(REQUIRED_CONFIG_FILE))
        .map_err(|e| ConfigErrors::single(format!("{REQUIRED_CONFIG_FILE}: {e}")))
}

// One item file as found: its path inside the directory, and its text or the
// error that says why there is none (already naming the file).
pub type ItemFile = (String, Result<String, String>);

// Every file but config.yaml, in load order, with its contents. A file that
// cannot be read, or whose path the config API could not name, is an entry
// with an error rather than the end of the reading: a push with three problems
// in three files should hear of all three. The outer error is a directory that
// cannot be listed at all.
pub fn read_item_files(dir: &Path) -> Result<Vec<ItemFile>, ConfigErrors> {
    let names = config_files(dir).map_err(ConfigErrors::single)?;
    Ok(names
        .into_iter()
        .filter(|name| name != REQUIRED_CONFIG_FILE)
        .map(|name| {
            let text = if is_config_path(&name) {
                fs::read_to_string(dir.join(&name)).map_err(|e| format!("{name}: {e}"))
            } else {
                Err(format!(
                    "{name}: rename it — configuration paths may only use letters, digits, \
                     '-', '_' and '.', in segments that do not start with a dot"
                ))
            };
            (name, text)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_path_is_relative_safe_and_yaml() {
        assert!(is_config_path("config.yaml"));
        assert!(is_config_path("sources/acme/a-1_b.yml"));
        for bad in [
            "../x.yaml",
            "a/.hidden.yaml",
            "a//b.yaml",
            "x.json",
            "",
            "a b.yaml",
        ] {
            assert!(!is_config_path(bad), "{bad}");
        }
        assert!(!is_config_path(&format!("{}.yaml", "a".repeat(600))));
        assert!(!is_config_path(&format!("{}x.yaml", "d/".repeat(16))));
    }

    #[test]
    fn a_safe_id_is_a_url_and_path_segment() {
        assert!(is_safe_id("src-d42.prod_1"));
        assert!(!is_safe_id(""));
        assert!(!is_safe_id(".hidden"));
        assert!(!is_safe_id("a/b"));
    }

    #[test]
    fn every_yaml_file_at_any_depth_is_found_hidden_ones_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("config.yaml"), "").unwrap();
        fs::create_dir_all(root.join("sources/acme")).unwrap();
        fs::write(root.join("sources/acme/a.yml"), "").unwrap();
        fs::write(root.join("notes.txt"), "").unwrap();
        fs::write(root.join(".swap.yaml"), "").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/x.yaml"), "").unwrap();
        // A dangling link is skipped, not an error
        std::os::unix::fs::symlink(root.join("nowhere"), root.join("gone.yaml")).unwrap();

        assert_eq!(
            config_files(root).unwrap(),
            ["config.yaml", "sources/acme/a.yml"]
        );
    }

    #[test]
    fn a_missing_directory_is_empty_and_an_unreadable_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(config_files(&dir.path().join("absent")).unwrap().is_empty());

        // A file where a folder is expected, below the top: an error naming it
        let err = walk(&dir.path().join("absent"), "x/", 0, &mut Vec::new()).unwrap_err();
        assert!(err.contains("absent"), "{err}");
    }

    #[test]
    fn a_link_loop_stops_at_the_depth_cap() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).unwrap();
        let err = config_files(dir.path()).unwrap_err();
        assert!(err.contains("nested more than"), "{err}");
    }

    #[test]
    fn config_yaml_errors_name_the_file() {
        #[derive(serde::Deserialize, Debug)]
        struct Server {
            port: u16,
        }
        let dir = tempfile::tempdir().unwrap();
        let err = read_config_yaml::<Server>(dir.path()).unwrap_err();
        assert!(err.errors[0].starts_with("config.yaml: "), "{err}");

        fs::write(dir.path().join("config.yaml"), "port: 1\n").unwrap();
        assert_eq!(read_config_yaml::<Server>(dir.path()).unwrap().port, 1);
    }

    #[test]
    fn item_files_come_in_order_each_with_its_text_or_its_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("config.yaml"), "").unwrap();
        fs::write(root.join("a b.yaml"), "").unwrap();
        fs::write(root.join("bytes.yaml"), [0xff, 0xfe]).unwrap();
        fs::write(root.join("good.yaml"), "x: 1\n").unwrap();

        let files = read_item_files(root).unwrap();
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["a b.yaml", "bytes.yaml", "good.yaml"]);
        let error = files[0].1.as_ref().unwrap_err();
        assert!(error.starts_with("a b.yaml: rename it"), "{error}");
        let error = files[1].1.as_ref().unwrap_err();
        assert!(error.starts_with("bytes.yaml: "), "{error}");
        assert_eq!(files[2].1.as_deref(), Ok("x: 1\n"));

        // A directory that cannot be listed is one error for the whole load
        std::os::unix::fs::symlink(root, root.join("loop")).unwrap();
        assert!(read_item_files(root).is_err());
    }
}
