use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::environment;
use crate::redact::redact_values;

// ETXTBSY: "text file busy", the start of a file still open for writing.
const TEXT_FILE_BUSY: i32 = 26;

// How much of the end of stderr is read back, and how much of it is kept once
// the credentials are out: a secret cut in two at the start is cut off whole.
const STDERR_READ: usize = 64 * 1024;
const STDERR_KEPT: usize = 4 * 1024;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_MAX_OUTPUT: usize = 64 * 1024 * 1024;

// One run of a script, described piece by piece and then started with `run`.
//
//   let output = Script::new("python3")
//       .arg("/srv/scripts/inventory.py")
//       .json("SOURCE_CONFIG", &settings)
//       .credentials(&credentials)
//       .timeout(Duration::from_secs(60))
//       .run()
//       .await?;
#[derive(Debug, Clone)]
pub struct Script {
    program: PathBuf,
    args: Vec<String>,
    directory: Option<PathBuf>,
    venv: Option<PathBuf>,
    variables: Vec<(String, String)>,
    // By the name of the field, as the service resolved them.
    credentials: HashMap<String, String>,
    input: Vec<u8>,
    timeout: Duration,
    max_output: usize,
    whole_stderr: bool,
}

// What a script that ended well said.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub stdout: Vec<u8>,
    // The end of it, or all of it with `whole_stderr`, without the values of
    // the credentials.
    pub stderr: String,
}

// Why there is no answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    // It never ran: no such file, no permission. The reason is the system's own
    // text, without the program.
    Start { program: String, why: String },
    // It ended with another code than 0. None: a signal ended it.
    Exit(Option<i32>),
    // It was stopped after this time.
    Timeout(Duration),
    // It was stopped after printing more than this many bytes.
    TooLong(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptError {
    pub failure: Failure,
    // As in Output. Empty for a script that was stopped or never ran.
    pub stderr: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.failure {
            Failure::Start { program, why } => {
                write!(f, "the script could not start: {program}: {why}")?;
            }
            Failure::Exit(Some(code)) => write!(f, "the script ended with code {code}")?,
            Failure::Exit(None) => f.write_str("the script was stopped by a signal")?,
            Failure::Timeout(limit) => {
                let seconds = limit.as_secs();
                write!(f, "the script did not end within {seconds} seconds")?;
            }
            Failure::TooLong(limit) => {
                write!(f, "the script printed more than {limit} bytes")?;
            }
        }
        // The last line is the one that says what happened, also in the
        // traceback of Python.
        match self.stderr.lines().rfind(|line| !line.trim().is_empty()) {
            Some(line) => write!(f, ": {}", line.trim()),
            None => Ok(()),
        }
    }
}

impl std::error::Error for ScriptError {}

impl Script {
    // The program to start: the script itself, or its interpreter with the
    // script as the first argument.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            directory: None,
            venv: None,
            variables: Vec::new(),
            credentials: HashMap::new(),
            input: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            max_output: DEFAULT_MAX_OUTPUT,
            whole_stderr: false,
        }
    }

    // No shell reads the arguments: they arrive as they are.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args(mut self, args: &[String]) -> Self {
        self.args.extend_from_slice(args);
        self
    }

    // Where it runs. Left out: where the service runs.
    pub fn directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.directory = Some(directory.into());
        self
    }

    // A Python virtual environment, by its folder.
    pub fn venv(mut self, venv: impl Into<PathBuf>) -> Self {
        self.venv = Some(venv.into());
        self
    }

    pub fn variable(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.variables.push((name.into(), value.into()));
        self
    }

    // A variable with a value of its own shape, as JSON.
    pub fn json(self, name: impl Into<String>, value: &impl Serialize) -> Self {
        // Only a map whose keys are no text, or a type that refuses, can fail:
        // no settings read from a file are either.
        let text = serde_json::to_string(value).expect("settings are JSON");
        self.variable(name, text)
    }

    // Each field as CREDENTIAL_<FIELD>, and kept out of everything the script
    // writes to stderr.
    pub fn credentials(mut self, credentials: &HashMap<String, String>) -> Self {
        self.credentials.extend(credentials.clone());
        self
    }

    // What it can read from its standard input. Left out: nothing. For what
    // can grow, since a variable has a limit of 128 KiB on Linux.
    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = input.into();
        self
    }

    // Duration::MAX: no limit, for a caller that drops the future of `run`
    // when its own time is over.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    // The most it may print, in bytes. usize::MAX: no limit.
    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output = bytes;
        self
    }

    // Keeps all it writes to stderr, to its last line break, and not only the
    // end. For a service that shows the text as it came: nothing limits it.
    pub fn whole_stderr(mut self) -> Self {
        self.whole_stderr = true;
        self
    }

    // Runs it to its end. Dropping the future stops the script, and all it
    // started, as running out of time does.
    pub async fn run(self) -> Result<Output, ScriptError> {
        let failed = |failure| ScriptError {
            failure,
            stderr: String::new(),
        };
        let no_start = |error: io::Error| {
            failed(Failure::Start {
                program: self.program.display().to_string(),
                why: error.to_string(),
            })
        };
        let mut child = spawn(&mut self.command()).await.map_err(no_start)?;
        let group = Group::of(&child);
        let work = self.talk(&mut child);
        let (stdout, stderr, status) = match tokio::time::timeout(self.timeout, work).await {
            Ok(Ok(done)) => done,
            Ok(Err(failure)) => return Err(failed(failure)),
            Err(_) => return Err(failed(Failure::Timeout(self.timeout))),
        };
        let status = status.map_err(no_start)?;
        // It ended by itself: what it left running on purpose is its own.
        group.leave();
        let mut stderr = redact_values(&String::from_utf8_lossy(&stderr), &self.credentials);
        if !self.whole_stderr {
            stderr = tail(&stderr);
        }
        if !status.success() {
            return Err(ScriptError {
                failure: Failure::Exit(status.code()),
                stderr,
            });
        }
        Ok(Output { stdout, stderr })
    }

    fn command(&self) -> Command {
        let mut command = environment::clean(&self.program);
        if let Some(venv) = &self.venv {
            environment::activate(&mut command, venv);
        }
        if let Some(directory) = &self.directory {
            command.current_dir(directory);
        }
        command.args(&self.args);
        for (name, value) in &self.variables {
            command.env(name, value);
        }
        for (field, value) in &self.credentials {
            command.env(format!("CREDENTIAL_{}", field.to_uppercase()), value);
        }
        // Without input there is no pipe: some programs read from one instead
        // of doing what their arguments say.
        let stdin = if self.input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        };
        command
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A group of its own, to be stopped with everything it started.
            .process_group(0)
            // Collects the script itself once it was stopped.
            .kill_on_drop(true);
        command
    }

    // Writes, reads and waits at the same time: a script that prints before it
    // has read everything would block on a full pipe otherwise.
    async fn talk(
        &self,
        child: &mut Child,
    ) -> Result<(Vec<u8>, Vec<u8>, io::Result<ExitStatus>), Failure> {
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let write = async {
            if let Some(mut stdin) = stdin {
                // One that never reads it closes the pipe, which is its right.
                let _ = stdin.write_all(&self.input).await;
            }
            Ok(())
        };
        let wait = async { Ok(child.wait().await) };
        let kept = if self.whole_stderr {
            usize::MAX
        } else {
            STDERR_READ
        };
        let (stdout, stderr, status, ()) = tokio::try_join!(
            read_all(stdout, self.max_output),
            async { Ok(read_end(stderr, kept).await) },
            wait,
            write,
        )?;
        Ok((stdout, stderr, status))
    }
}

// Everything it prints, or an error as soon as it is too much.
async fn read_all(mut from: impl AsyncRead + Unpin, max: usize) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    // One byte more than allowed says that there was more.
    let mut limited = (&mut from).take((max as u64).saturating_add(1));
    // A pipe that breaks is read as one that ended: the exit code says why.
    let _ = limited.read_to_end(&mut all).await;
    if all.len() > max {
        return Err(Failure::TooLong(max));
    }
    Ok(all)
}

// The end of a text of any length: at least its last `kept` bytes.
async fn read_end(mut from: impl AsyncRead + Unpin, kept: usize) -> Vec<u8> {
    let mut end = Vec::new();
    let mut part = [0; 8 * 1024];
    while let Ok(read @ 1..) = from.read(&mut part).await {
        end.extend_from_slice(&part[..read]);
        if end.len() > kept.saturating_mul(2) {
            end.drain(..end.len() - kept);
        }
    }
    end
}

fn tail(text: &str) -> String {
    let text = text.trim_end();
    let start = text.ceil_char_boundary(text.len().saturating_sub(STDERR_KEPT));
    text[start..].to_string()
}

// Starts it, trying again for a moment while its file is busy.
//
// A file that some process has open for writing can't be started, and that need
// not be anyone who writes it: a child started by another thread holds a copy
// of the descriptor until its own program begins. It takes microseconds, and
// nothing ran, so trying again is safe.
//
// `Script` does this itself. It is here for a service that has its own way to
// follow a script, next to `environment::clean`.
pub async fn spawn(command: &mut Command) -> io::Result<Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(TEXT_FILE_BUSY) && tries < 5 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(10 * tries)).await;
            }
            started => return started,
        }
    }
}

// The script and everything it started. Dropped, it is stopped: a script that
// ran out of time would otherwise leave its children behind.
struct Group(Option<Pid>);

impl Group {
    fn of(child: &Child) -> Self {
        let id = child.id().and_then(|id| i32::try_from(id).ok());
        Self(id.and_then(Pid::from_raw))
    }

    fn leave(mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

// Whether a script named in a repository is a file inside it, and where: the
// path is what someone wrote in a configuration.
pub fn find(root: &Path, path: &str) -> Result<PathBuf, String> {
    let inside = !path.is_empty()
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".." | ".git"));
    if !inside {
        return Err(format!("'{path}' is not a path inside the repository"));
    }
    // Links are followed here, and must not lead out.
    let missing = |_| format!("there is no file '{path}' in it");
    let root = root.canonicalize().map_err(missing)?;
    let file = root.join(path).canonicalize().map_err(missing)?;
    if !file.starts_with(&root) {
        return Err(format!("'{path}' is a link out of the repository"));
    }
    if !file.is_file() {
        return Err(format!("'{path}' is not a file"));
    }
    Ok(file)
}
