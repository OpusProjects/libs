use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use tokio::time::{Instant, timeout_at};

use crate::connect::Session;
use crate::run::{End, NotSent, Piece};
use crate::script::{interpreter, shell_quote, under_sh};
use crate::windows;

// A script that runs on a host under a time limit, can be stopped, and says
// for certain whether it started and how it ended.
//
// Closing an SSH session does not stop what it runs, so nothing here relies
// on that: a small launcher on the host starts the script in a process group
// of its own, stops the whole group when the time is up, and leaves a private
// folder, named after the job, that `Session::stop_job` finds from any other
// session, even after the service that started the job was restarted.
#[derive(Clone)]
pub struct Job {
    pub id: JobId,
    pub platform: Platform,
    // What to run. Without a #! line, /bin/sh reads it; on Windows it is
    // always PowerShell.
    pub script: Vec<u8>,
    // Seen by anybody who lists the processes of the host: no secrets here.
    pub args: Vec<String>,
    // Environment variables of the script. They travel over the input of the
    // session, in no command line, so this is the place for a secret.
    pub variables: BTreeMap<String, String>,
    // Run as this other user, with `sudo -n`: it must need no password. Not
    // on Windows.
    pub sudo: Option<String>,
    // It may run this long…
    pub limit: Duration,
    // …and has this long to end by itself once told to, before it is killed.
    pub grace: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    // Windows with the OpenSSH server.
    Windows,
}

// The name of one run of a job, never used twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobId(String);

impl JobId {
    pub fn random() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the system gives random bytes");
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    // One that was stored before. It becomes part of a path and of a command
    // line, so nothing but what random() makes is accepted.
    pub fn parse(text: &str) -> Option<Self> {
        let good = text.len() == 32
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'));
        good.then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

// How a job ended, as far as anybody can tell.
#[derive(Debug, Clone, PartialEq)]
pub enum JobEnd {
    // The script never started, and why.
    NotStarted(String),
    Code {
        code: i64,
        // It was told to stop because its time was up.
        timed_out: bool,
        // Somebody stopped it.
        stopped: bool,
    },
    // It may have run, and may still be running.
    Unknown(String),
}

// Beyond the limit of the job itself: for the host to answer at first, and
// for its last words at the end.
const MARGIN: Duration = Duration::from_secs(60);
// After the launcher says that the script ended, the rest of the output is
// waited for only this long: something the script left in the background can
// hold it open for ever.
const LAST_WORDS: Duration = Duration::from_secs(2);

impl Job {
    // What is wrong with it, before any host is reached.
    pub fn errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for name in self.variables.keys() {
            let good = !name.is_empty()
                && !name.as_bytes()[0].is_ascii_digit()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !good {
                errors.push(format!(
                    "'{name}' is not a variable name (letters, digits, '_')"
                ));
            }
        }
        if (self.variables.values().chain(&self.args)).any(|value| value.contains('\0')) {
            errors.push("a variable or an argument holds a zero byte".to_string());
        }
        if self.limit < Duration::from_secs(1) {
            errors.push("the time limit must be at least one second".to_string());
        }
        match (self.platform, &self.sudo) {
            (Platform::Windows, Some(_)) => errors.push("Windows has no sudo".to_string()),
            (Platform::Unix, Some(user)) if !is_user(user) => {
                errors.push(format!("'{user}' is not a user name"));
            }
            _ => {}
        }
        if self.platform == Platform::Unix
            && let Err(why) = interpreter(&self.script)
        {
            errors.push(why);
        }
        errors
    }

    // The command line that starts it, and what goes to its input.
    fn command(&self) -> (String, Vec<u8>) {
        if self.platform == Platform::Windows {
            return windows::start(self);
        }
        let first = self.first_script();
        let mut args = vec![
            self.id.to_string(),
            first.len().to_string(),
            (first.len() + self.script.len()).to_string(),
            self.limit.as_secs().to_string(),
            self.grace.as_secs().max(1).to_string(),
        ];
        args.extend(self.args.iter().cloned());
        let line = as_user(self.sudo.as_deref(), &under_sh(LAUNCHER, &args));
        let mut input = first.into_bytes();
        input.extend_from_slice(&self.script);
        (line, input)
    }

    // The little script that comes before the real one, in a file that
    // removes itself first: it sets the variables and turns into the script.
    fn first_script(&self) -> String {
        let mut text = "rm -f -- \"$0\"\n".to_string();
        for (name, value) in &self.variables {
            text.push_str(&format!("{name}={}\nexport {name}\n", shell_quote(value)));
        }
        let program = interpreter(&self.script)
            .ok()
            .flatten()
            .unwrap_or_else(|| "/bin/sh".to_string());
        text.push_str(&format!("exec {program} \"${{0%/*}}/script\" \"$@\"\n"));
        text
    }
}

// A user name goes into a command line without quotes.
fn is_user(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn as_user(user: Option<&str>, line: &str) -> String {
    match user {
        Some(user) => {
            let line = line.strip_prefix("exec ").unwrap_or(line);
            format!("exec sudo -n -u {user} -- {line}")
        }
        None => line.to_string(),
    }
}

// Runs on the host, in any POSIX sh. Its arguments: the id of the job, the
// size of the first script and of both, the limit and the grace in seconds,
// and then those of the script. It holds no single quote.
//
// It speaks to us in lines of its own on the standard error, each marked with
// a record separator and the id:
//   refused <why>          nothing was started
//   started                the script runs from now on
//   ended <code> <how>     how: no, timeout or stopped
//
// In order:
// - what it needs is there, `timeout` with a way to insist (-k) above all: a
//   host where nothing could stop the script doesn't get to start it;
// - the private folder of the job. mkdir fails if it exists, so the same job
//   never starts twice on a host;
// - both scripts arrive in one file, whose size tells a cut session from a
//   complete one, and are taken apart;
// - the script starts in a process group of its own: setsid makes one, and
//   where there is none (macOS, BSD) GNU timeout does it itself;
// - when its time was up or somebody stopped it, whatever is left of the
//   group is killed. After a normal end it is not: a script may start a
//   service and leave it running;
// - the folder goes before we are told that it ended: whoever knows that a
//   job is over finds nothing of it;
// - if the launcher itself is told to end, so is the script.
const LAUNCHER: &str = r#"id=$1; first=$2; size=$3; limit=$4; grace=$5; shift 5
say() { printf "\036%s %s\n" "$id" "$*" >&2; }
refuse() { say refused "$*"; exit 126; }
for c in timeout head tail wc tr mkdir cat rm date; do
command -v "$c" >/dev/null 2>&1 || refuse "the host has no $c command"
done
timeout -k 1 9 true >/dev/null 2>&1 || refuse "the timeout command of the host has no -k option"
d="${TMPDIR:-/tmp}/ssh-job.$id"
(umask 077; mkdir "$d") 2>/dev/null || refuse "the folder $d could not be created"
p=
trap "rm -rf -- \"$d\"" EXIT
trap "[ -z \"\$p\" ] || kill -TERM -\$p 2>/dev/null; exit 143" HUP INT TERM
(umask 077; cat >"$d/all") || refuse "the script could not be written"
[ "$(wc -c <"$d/all" | tr -d " ")" = "$size" ] || refuse "the script arrived incomplete"
(umask 077; head -c "$first" "$d/all" >"$d/first" && tail -c "+$((first + 1))" "$d/all" >"$d/script") || refuse "the script could not be written"
rm -f -- "$d/all"
[ ! -e "$d/stopped" ] || refuse "it was stopped before it started"
g=; command -v setsid >/dev/null 2>&1 && g=setsid
began=$(date +%s)
$g timeout -k "$grace" "$limit" /bin/sh "$d/first" "$@" </dev/null &
p=$!
echo "$p" >"$d/pid"
say started
wait "$p"; code=$?
how=no
if [ -e "$d/stopped" ]; then how=stopped
elif [ "$(($(date +%s) - began))" -ge "$limit" ]; then
case "$code" in 124|137|143) how=timeout;; esac
fi
[ "$how" = no ] || kill -KILL "-$p" 2>/dev/null
rm -rf -- "$d"
say ended "$code" "$how"
exit "$code""#;

// Stops a job from another session. Its arguments: the id and the grace.
//
// The folder must belong to whoever runs this: anybody could make one of that
// name in a shared /tmp, with the number of a process that isn't ours.
//
// It ends with 0 when the job was stopped, and with 3 when there is none.
const STOPPER: &str = r#"d="${TMPDIR:-/tmp}/ssh-job.$1"; grace=$2
[ -d "$d" ] && [ -n "$(find "$d" -prune -user "$(id -u)" 2>/dev/null)" ] || exit 3
: >"$d/stopped" || exit 3
n=0; p=
while [ -d "$d" ] && [ "$n" -lt 10 ]; do
p=$(cat "$d/pid" 2>/dev/null)
[ -z "$p" ] || break
sleep 1; n=$((n + 1))
done
case "$p" in ""|*[!0-9]*) exit 3;; esac
kill -TERM "-$p" 2>/dev/null
n=0
while kill -0 "-$p" 2>/dev/null; do
if [ "$n" -ge "$grace" ]; then kill -KILL "-$p" 2>/dev/null; break; fi
sleep 1; n=$((n + 1))
done
exit 0"#;

impl Session {
    // Runs a job to its end. `output` gets what the script prints, as it
    // comes; the lines of the launcher are taken out of it.
    //
    // NotSent and NotStarted mean that nothing ran. Unknown means that nobody
    // can tell, and starting it again could run it twice.
    pub async fn run_job(
        &self,
        job: &Job,
        mut output: impl FnMut(Stream, &[u8]),
    ) -> Result<JobEnd, NotSent> {
        let errors = job.errors();
        if !errors.is_empty() {
            return Err(NotSent(errors.join("; ")));
        }
        let (command, input) = job.command();
        let mut running = self.start(&command, Some(input)).await?;
        let mut notes = Notes::new(&job.id);
        let mut started = false;
        let mut ended = None;
        // What was said before the script started: why sudo refused, say.
        let mut before = Vec::new();
        let mut deadline = Instant::now() + MARGIN;
        let end = loop {
            let piece = match timeout_at(deadline, running.next()).await {
                Ok(Some(piece)) => piece,
                Ok(None) | Err(_) => break None,
            };
            let data = match piece {
                Piece::Stdout(data) => {
                    output(Stream::Stdout, &data);
                    continue;
                }
                Piece::Stderr(data) => data,
                Piece::End(end) => break Some(end),
            };
            let (text, said) = notes.read(&data);
            if !started {
                before.extend_from_slice(&text);
            }
            if !text.is_empty() {
                output(Stream::Stderr, &text);
            }
            for note in said {
                match note {
                    Note::Refused(why) => return Ok(JobEnd::NotStarted(why)),
                    Note::Started => {
                        started = true;
                        deadline = Instant::now() + job.limit + job.grace + MARGIN;
                    }
                    Note::Ended(end) => {
                        ended = Some(end);
                        deadline = Instant::now() + LAST_WORDS;
                    }
                }
            }
        };
        let rest = notes.rest();
        if !rest.is_empty() {
            output(Stream::Stderr, &rest);
        }
        Ok(match (ended, end) {
            (Some(ended), _) => ended,
            (None, Some(End::Refused)) => {
                JobEnd::NotStarted("the host runs no commands for this account".to_string())
            }
            // The launcher speaks before it starts anything, so a session
            // that ended in order without a word from it started nothing.
            (None, Some(End::Code(code))) if !started => {
                before.extend_from_slice(&rest);
                let said = String::from_utf8_lossy(&before);
                let last = said.trim().lines().last().unwrap_or("no reason given");
                JobEnd::NotStarted(format!("{last} (exit code {code})"))
            }
            (None, Some(End::Lost)) => JobEnd::Unknown("the connection was lost".to_string()),
            (None, Some(_)) => {
                JobEnd::Unknown("the session ended without saying how the script did".to_string())
            }
            (None, None) => JobEnd::Unknown("the host stopped answering".to_string()),
        })
    }

    // Stops a job that runs on this host, whoever started it and from
    // whichever session: asks it to end, and kills it after the grace. It
    // needs the same user and the same sudo as the job. False: there is no
    // such job here now.
    pub async fn stop_job(
        &self,
        id: &JobId,
        platform: Platform,
        sudo: Option<&str>,
        grace: Duration,
    ) -> Result<bool, String> {
        if let Some(user) = sudo
            && !is_user(user)
        {
            return Err(format!("'{user}' is not a user name"));
        }
        let grace = grace.as_secs().max(1);
        let command = match platform {
            Platform::Unix => as_user(
                sudo,
                &under_sh(STOPPER, &[id.to_string(), grace.to_string()]),
            ),
            Platform::Windows => windows::stop(id),
        };
        let running = self
            .start(&command, None)
            .await
            .map_err(|e| e.to_string())?;
        let limit = Duration::from_secs(grace) + MARGIN;
        let finished = tokio::time::timeout(limit, running.finish(4096))
            .await
            .map_err(|_| "the host stopped answering".to_string())?;
        match finished.end {
            End::Code(0) => Ok(true),
            End::Code(3) => Ok(false),
            end => Err(format!(
                "{} ({end:?})",
                String::from_utf8_lossy(&finished.stderr).trim()
            )),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Note {
    Refused(String),
    Started,
    Ended(JobEnd),
}

// Takes the lines of the launcher out of the standard error, whatever way it
// was cut into pieces.
struct Notes {
    mark: Vec<u8>,
    // What could still be the start of a line of the launcher.
    held: Vec<u8>,
}

impl Notes {
    fn new(id: &JobId) -> Self {
        Self {
            mark: format!("\u{1e}{id} ").into_bytes(),
            held: Vec::new(),
        }
    }

    fn read(&mut self, data: &[u8]) -> (Vec<u8>, Vec<Note>) {
        self.held.extend_from_slice(data);
        let (mut text, mut notes) = (Vec::new(), Vec::new());
        loop {
            let found = (self.held.windows(self.mark.len())).position(|w| w == self.mark);
            let Some(at) = found else {
                // Keep back only an end that the next piece could complete.
                let longest = self.held.len().min(self.mark.len() - 1);
                let keep = (1..=longest)
                    .rev()
                    .find(|n| self.held.ends_with(&self.mark[..*n]))
                    .unwrap_or(0);
                let free = self.held.len() - keep;
                text.extend(self.held.drain(..free));
                return (text, notes);
            };
            text.extend(self.held.drain(..at));
            let Some(line) = self.held.iter().position(|b| *b == b'\n') else {
                return (text, notes);
            };
            let line: Vec<u8> = self.held.drain(..=line).collect();
            let said = String::from_utf8_lossy(&line[self.mark.len()..]);
            notes.extend(note(said.trim_end()));
        }
    }

    fn rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }
}

fn note(line: &str) -> Option<Note> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    match word {
        "refused" => Some(Note::Refused(rest.to_string())),
        "started" => Some(Note::Started),
        "ended" => {
            let (code, how) = rest.split_once(' ')?;
            Some(Note::Ended(JobEnd::Code {
                code: code.parse().ok()?,
                timed_out: how == "timeout",
                stopped: how == "stopped",
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(script: &str) -> Job {
        Job {
            id: JobId::random(),
            platform: Platform::Unix,
            script: script.as_bytes().to_vec(),
            args: vec!["a b".to_string()],
            variables: BTreeMap::from([("TOKEN".to_string(), "s3c'ret".to_string())]),
            sudo: None,
            limit: Duration::from_secs(10),
            grace: Duration::from_secs(1),
        }
    }

    #[test]
    fn an_id_is_read_back_and_nothing_else_is() {
        let id = JobId::random();
        assert_eq!(JobId::parse(id.as_str()), Some(id.clone()));
        assert_ne!(JobId::random(), id);
        assert_eq!(JobId::parse("../../etc"), None);
        assert_eq!(JobId::parse(&"A".repeat(32)), None);
    }

    #[test]
    fn a_secret_is_in_the_input_and_not_in_the_command_line() {
        let (line, input) = job("#!/usr/bin/env python3\nprint(1)\n").command();
        assert!(!line.contains("s3c"), "{line}");
        let input = String::from_utf8(input).unwrap();
        assert!(input.contains(r"TOKEN='s3c'\''ret'"), "{input}");
        assert!(input.contains("exec python3 "), "{input}");
        assert!(line.ends_with("'10' '1' 'a b'"), "{line}");
    }

    #[test]
    fn sudo_goes_around_the_launcher() {
        let mut job = job("id\n");
        job.sudo = Some("root".to_string());
        let (line, _) = job.command();
        assert!(line.starts_with("exec sudo -n -u root -- /bin/sh -c '"));
    }

    #[test]
    fn what_cannot_work_is_named() {
        assert!(job("id\n").errors().is_empty());
        let mut bad = job("#!/bin/sh; id\n");
        bad.variables = BTreeMap::from([
            ("9X".to_string(), String::new()),
            (String::new(), "\0".to_string()),
        ]);
        bad.limit = Duration::ZERO;
        bad.sudo = Some("-u root".to_string());
        assert_eq!(bad.errors().len(), 6, "{:?}", bad.errors());
        bad = job("Get-Date");
        bad.platform = Platform::Windows;
        bad.sudo = Some("root".to_string());
        assert_eq!(bad.errors(), ["Windows has no sudo"]);
    }

    #[test]
    fn the_lines_of_the_launcher_are_found_however_they_are_cut() {
        let id = JobId::random();
        let all = format!(
            "one\n\u{1e}{id} started\ntwo \u{1e}not ours\n\u{1e}{id} other\n\u{1e}{id} ended x no\n\u{1e}{id} ended 7 timeout\nthree\u{1e}"
        );
        for size in [1, 2, 5, 40, 1000] {
            let mut notes = Notes::new(&id);
            let (mut text, mut said) = (Vec::new(), Vec::new());
            for piece in all.as_bytes().chunks(size) {
                let (more, new) = notes.read(piece);
                text.extend(more);
                said.extend(new);
            }
            text.extend(notes.rest());
            assert_eq!(
                String::from_utf8(text).unwrap(),
                "one\ntwo \u{1e}not ours\nthree\u{1e}"
            );
            let ended = JobEnd::Code {
                code: 7,
                timed_out: true,
                stopped: false,
            };
            assert_eq!(said, [Note::Started, Note::Ended(ended)]);
        }
        assert_eq!(
            note("refused no such command"),
            Some(Note::Refused("no such command".to_string()))
        );
    }
}
