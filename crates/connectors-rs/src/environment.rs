use std::path::Path;

use tokio::process::Command;

// What a script keeps from the service's own environment. Everything else is
// left out: it holds the service's keys and the credentials of other scripts.
//
// - PATH: a `#!/usr/bin/env python3` line finds the interpreter through it,
//   and so does anything the script runs itself
// - HOME, TMPDIR: tools that read their settings or write temporary files
// - LANG, LC_ALL, TZ: locale and time zone
// - PYTHONPATH: libraries shared by the scripts of one place
// - the proxy and CA variables: scripts reach their systems over HTTPS, often
//   through a proxy or with a private CA. requests and urllib read the
//   lowercase proxy names, curl reads both
pub const PASSED_ON: [&str; 19] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "TZ",
    "PYTHONPATH",
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
];

// A command that sees PASSED_ON and nothing else of this process.
pub(crate) fn clean(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for name in PASSED_ON {
        // var_os: a value that is not UTF-8 is passed on as it is.
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

// Puts a Python virtual environment first, as its `activate` does: python3 is
// then the one with the packages, and scripts in other languages see no
// difference.
pub(crate) fn activate(command: &mut Command, venv: &Path) {
    let rest = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(venv.join("bin")).chain(std::env::split_paths(&rest));
    // Only a folder with a colon in its name can't be in it.
    command.env("PATH", std::env::join_paths(paths).unwrap_or(rest.clone()));
    command.env("VIRTUAL_ENV", venv);
}
