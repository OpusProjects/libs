// The command line that runs a script sent over standard input.

// A value as one shell word, whatever it holds: in single quotes, each single
// quote closed, escaped and reopened.
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

// A command line that /bin/sh runs whatever the login shell of the account is
// (csh and fish can't read the syntax of sh): `inner` in single quotes, and
// `args` quoted after it as $1, $2… The caller writes `inner`, and it must
// hold no single quote.
pub fn under_sh(inner: &str, args: &[String]) -> String {
    debug_assert!(!inner.contains('\''), "{inner}");
    let mut line = format!("exec /bin/sh -c '{inner}' sh");
    for arg in args {
        line.push(' ');
        line.push_str(&shell_quote(arg));
    }
    line
}

// Runs a script sent on standard input as a FILE, as it would run from a
// checkout: the host's /bin/sh writes what arrives to a private temporary
// file, runs it with the interpreter its #! line names (with that line's
// flags; env and its own options skipped) or, without one, the login shell of
// the account, and removes it when the run ends.
//
// A file and not `sh -c "$script"`: $0, $BASH_SOURCE, __file__ and the
// arguments of node are what the script expects, and an argument that starts
// with "-" is never taken for an option of the interpreter. The script's own
// standard input is empty, so nothing in it waits on the connection, and
// nothing is printed before the whole script has arrived.
//
// `name` starts the name of the file, so that people know whose it is; it is
// letters, digits and dashes. Nothing here limits the time: `job` does.
pub fn stream_command(name: &str, script: &[u8], args: &[String]) -> Result<String, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(format!("'{name}' cannot start a file name"));
    }
    let run = interpreter(script)?.unwrap_or_else(|| r#""${SHELL:-/bin/sh}""#.to_string());
    // Step by step, on the host:
    // - files an earlier run left (cut while the script hung: sshd sends no
    //   signal then, so its trap never ran) are removed once a day old, with
    //   POSIX find only, no -maxdepth, for AIX;
    // - a private file: mktemp, or where there is none (base AIX) one named
    //   after this shell, created only if absent (noclobber), mode 600;
    // - the script, then its size checked against what was sent: a session
    //   cut half-way ends `cat` as cleanly as the end of the script does, and
    //   a part of a script is never run;
    // - run, standard input empty; the file removed on exit.
    let size = script.len();
    Ok(under_sh(
        &format!(
            r#"d="${{TMPDIR:-/tmp}}"; find "$d/." ! -name . -prune -name "{name}.*" -user "$(id -u)" -mtime +0 -exec rm -f {{}} + 2>/dev/null; t=$(mktemp "$d/{name}.XXXXXX" 2>/dev/null) || {{ t="$d/{name}.$$"; (set -C; umask 077; : >"$t") || exit 1; }}; trap "rm -f -- \"$t\"" EXIT; trap "exit 129" HUP; trap "exit 130" INT; trap "exit 143" TERM; cat >"$t" || exit 1; [ "$(wc -c <"$t" | tr -d " ")" = {size} ] || {{ echo "{name}: the script arrived incomplete" >&2; exit 75; }}; {run} "$t" "$@" </dev/null"#
        ),
        args,
    ))
}

// The interpreter the #! line of a script names, with the flags it gives it:
// `#!/bin/bash -e` is "/bin/bash -e", and `#!/usr/bin/env -S python3 -u` is
// "python3 -u". None without a #! line. Every word must be a plain name or
// flag, since it is written into a command line.
pub(crate) fn interpreter(script: &[u8]) -> Result<Option<String>, String> {
    let first = script.split(|b| *b == b'\n').next().unwrap_or_default();
    let first = String::from_utf8_lossy(first);
    let Some(rest) = first.strip_prefix("#!") else {
        return Ok(None);
    };
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    if words.first().is_some_and(|w| w.ends_with("/env")) {
        words.remove(0);
        while words.first().is_some_and(|w| w.starts_with('-')) {
            words.remove(0);
        }
    }
    let plain = |w: &&str| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '='))
    };
    if words.is_empty() || !words.iter().all(plain) {
        return Err(format!(
            "its #! line '{}' names no plain program",
            first.trim()
        ));
    }
    Ok(Some(words.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_one_shell_word() {
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(
            under_sh("echo", &["a b".to_string()]),
            "exec /bin/sh -c 'echo' sh 'a b'"
        );
    }

    #[test]
    fn the_interpreter_comes_from_the_first_line() {
        let of = |script: &str| interpreter(script.as_bytes());
        assert_eq!(of("uname -r\n"), Ok(None));
        assert_eq!(of("#!/bin/bash -e\n"), Ok(Some("/bin/bash -e".into())));
        assert_eq!(
            of("#!/usr/bin/env -S python3 -u\n"),
            Ok(Some("python3 -u".into()))
        );
        assert!(of("#!/bin/sh; rm -rf /\n").is_err());
        assert!(of("#!/usr/bin/env\n").is_err());
        assert!(of("#!\n").is_err());
    }

    #[test]
    fn a_streamed_script_runs_from_a_file_with_its_size_checked() {
        let line = stream_command("my-service", b"#!/bin/sh\nid\n", &["--all".into()]).unwrap();
        assert!(line.contains(r#"/bin/sh "$t" "$@" </dev/null"#), "{line}");
        assert!(line.contains("= 13 ]"), "{line}");
        assert!(line.contains("/my-service.XXXXXX"), "{line}");
        assert!(line.ends_with("sh '--all'"), "{line}");
        let line = stream_command("my-service", b"id\n", &[]).unwrap();
        assert!(line.contains(r#""${SHELL:-/bin/sh}" "$t""#), "{line}");
        assert!(stream_command("a b", b"id\n", &[]).is_err());
        assert!(stream_command("", b"id\n", &[]).is_err());
    }
}
