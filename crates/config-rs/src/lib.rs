// config-rs — the configuration folder of a REST API service.
//
// A service keeps its configuration as a folder of YAML files: config.yaml with
// the server's settings, and any number of files with items. What the sections
// are, what an item looks like and which settings need a restart is each
// service's own. Everything around that is not, and is here:
//
// - `yaml`: reading YAML strictly, into a type or into a tree of values
// - `files`: which files make up the folder, and reading them
// - `items`: the items of those files by section, with every problem at once
// - `errors`: everything wrong with a folder, as a list
// - `store`: the folder as something a running process can stage a change in,
//   validate whole, and commit file by file with atomic renames
// - `reload`: the report of what a reload changed and what waits for a restart
// - `keys`: the API keys across a reload, checked before and swapped after
// - `api`: the logic of the /api/v1/config routes, over a `ConfigHost` the
//   service implements (what a reload does is the service's business)
// - `handlers`: those routes' handlers with their OpenAPI annotations, written
//   into the service by the `config_handlers!` macro
//
// Who a caller is comes from auth-rs, and the errors and the audit events from
// web-rs. Neither of them knows this crate.

pub mod api;
pub mod errors;
pub mod files;
// `#[macro_export]` puts the macro at the root of the crate, so this module has
// nothing to offer by its own name.
mod handlers;
pub mod items;
pub mod keys;
pub mod reload;
pub mod store;
pub mod yaml;

pub use api::{
    ConfigApiConfig, ConfigBundle, ConfigFileInfo, ConfigHost, ConfigInventory, ConfigMetric,
    ConfigRejected, ReloadQuery, ValidationResult, WriteResult,
};
pub use errors::ConfigErrors;
pub use files::{
    REQUIRED_CONFIG_FILE, config_files, is_config_path, is_safe_id, read_config_yaml,
    read_item_files,
};
pub use items::Items;
pub use reload::{Pending, SectionDelta, changed_keys};
pub use store::{
    ConfigChange, ConfigFileStat, ConfigStore, FsConfigStore, Loader, directory_etag, sha256_hex,
};
// What `config_handlers!` names in the code it writes, so a service that calls
// it needs no import for it.
#[doc(hidden)]
pub use web_rs::{ApiError, ErrorBody};
