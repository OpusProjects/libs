// What a project item means when it leaves a key out. Functions, because that
// is what `#[serde(default = "...")]` takes; it takes a path too, so an item
// names them as they are:
//
//   #[serde(default = "projects_rs::default_branch")]
//   pub branch: String,

// The branch that is pulled.
pub fn default_branch() -> String {
    "main".to_string()
}

// How long a clone or a pull may take before it is stopped. A remote that
// never answers would otherwise hold up whatever waits for the pull.
pub fn default_timeout_seconds() -> u64 {
    300
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Item {
        #[serde(default = "crate::default_branch")]
        branch: String,
        #[serde(default = "crate::default_timeout_seconds")]
        timeout_seconds: u64,
    }

    #[test]
    fn an_item_that_leaves_them_out_gets_the_defaults() {
        let item: Item = serde_json::from_str("{}").unwrap();
        assert_eq!(item.branch, default_branch());
        assert_eq!(item.branch, "main");
        assert_eq!(item.timeout_seconds, default_timeout_seconds());
        assert_eq!(item.timeout_seconds, 300);
    }
}
