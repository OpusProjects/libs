use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::process::Command;
use tracing::{debug, info};

// Where the virtual environments are, next to the checkouts and not in them
// (`<projects_dir>/.venvs/<project>`): a pull resets its checkout, and an
// environment inside it would be wiped, or half wiped, on every update.
pub const VENVS_DIR: &str = ".venvs";

pub type VenvFuture<'a> = Pin<Box<dyn Future<Output = Result<VenvOutcome, VenvError>> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenvOutcome {
    // The requirements were installed, in a new environment or the one there was.
    Installed,
    // requirements.txt is as it was at the last install: nothing ran.
    Unchanged,
    // The checkout has no requirements.txt: nothing to build, and no error.
    NoRequirements,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VenvError {
    pub message: String,
}

impl std::fmt::Display for VenvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for VenvError {}

// VenvPort: keep the virtual environment of a project in step with the
// requirements.txt in its checkout. The trait exists so that what pulls a
// project can be tested without Python.
pub trait VenvPort: Send + Sync {
    // Brings `<projects_dir>/.venvs/<project_id>` in step with
    // `<projects_dir>/<project_id>/requirements.txt`. How long it may take is
    // the caller's to say: dropping the future stops it.
    fn ensure(&self, projects_dir: &Path, project_id: &str) -> VenvFuture<'_>;
}

// The folder with the programs of a project's environment, once it has been
// built: what goes first on the PATH of its scripts.
//
// It looks at what is on disk, not at what the project asks for. That costs one
// stat next to starting a process.
pub fn bin_dir(projects_dir: &Path, project_id: &str) -> Option<String> {
    let bin = folder(projects_dir, project_id).join("bin");
    bin.is_dir().then(|| bin.to_string_lossy().into_owned())
}

fn folder(projects_dir: &Path, project_id: &str) -> PathBuf {
    projects_dir.join(VENVS_DIR).join(project_id)
}

// VenvPort with `python3 -m venv` and the environment's own pip: the tools
// someone would use to look into a problem are the ones used here.
//
// The requirements.txt that was installed is copied into the environment, and a
// later run that finds the same text does nothing. That makes it cheap enough
// to call after every pull: two files are read.
#[derive(Debug, Default)]
pub struct PyVenv;

impl PyVenv {
    pub fn new() -> Self {
        Self
    }
}

impl VenvPort for PyVenv {
    fn ensure(&self, projects_dir: &Path, project_id: &str) -> VenvFuture<'_> {
        let requirements = projects_dir.join(project_id).join("requirements.txt");
        let venv = folder(projects_dir, project_id);
        let project = project_id.to_string();
        Box::pin(async move { build(&requirements, &venv, &project).await })
    }
}

async fn build(requirements: &Path, venv: &Path, project: &str) -> Result<VenvOutcome, VenvError> {
    let wanted = match tokio::fs::read_to_string(requirements).await {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            debug!(%project, "No requirements.txt, no venv to build");
            return Ok(VenvOutcome::NoRequirements);
        }
        Err(e) => {
            return Err(VenvError {
                message: format!("read '{}': {e}", requirements.display()),
            });
        }
    };

    let marker = venv.join(".requirements.installed");
    if let Ok(installed) = tokio::fs::read_to_string(&marker).await
        && installed == wanted
    {
        debug!(%project, "requirements.txt unchanged, venv kept");
        return Ok(VenvOutcome::Unchanged);
    }

    // pip is the last thing that `python3 -m venv` brings. Without it the
    // environment was cut off while it was made, and making it again completes
    // it.
    let pip = venv.join("bin").join("pip");
    if !tokio::fs::try_exists(&pip).await.unwrap_or(false) {
        let folder = venv.display();
        info!(%project, venv = %folder, "Creating virtualenv");
        let mut command = Command::new("python3");
        command.arg("-m").arg("venv").arg(venv);
        run(command, "python3 -m venv").await?;
    }

    info!(%project, "Installing requirements into the virtualenv");
    let mut command = Command::new(pip);
    command
        .arg("install")
        .arg("--disable-pip-version-check")
        .arg("-r")
        .arg(requirements);
    run(command, "pip install -r requirements.txt").await?;

    // Written only after an install that worked: one that failed is tried
    // again the next time.
    tokio::fs::write(&marker, &wanted)
        .await
        .map_err(|e| VenvError {
            message: format!("write venv marker: {e}"),
        })?;
    Ok(VenvOutcome::Installed)
}

// Not a `Script`: pip is the service's own tool, and reads its settings (an
// index of packages, for example) from variables that no script gets.
async fn run(mut command: Command, what: &str) -> Result<(), VenvError> {
    // Stopped when the future is dropped, which is what the caller's timeout
    // does: a pip that hangs must not go on installing.
    command.kill_on_drop(true);
    let output = command.output().await.map_err(|e| VenvError {
        message: format!("failed to run {what}: {e}"),
    })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(VenvError {
        message: format!("{what} failed ({}): {}", output.status, stderr.trim()),
    })
}

// VenvPort for tests: it builds nothing, answers what it was told to, and
// counts how often it was asked.
#[derive(Debug, Default)]
pub struct MockVenv {
    calls: AtomicUsize,
    fail_with: Option<String>,
}

impl MockVenv {
    // One where every install works.
    pub fn new() -> Self {
        Self::default()
    }

    // One where every install fails with this message.
    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            fail_with: Some(message.into()),
            ..Self::default()
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl VenvPort for MockVenv {
    fn ensure(&self, _projects_dir: &Path, _project_id: &str) -> VenvFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = match &self.fail_with {
            Some(message) => Err(VenvError {
                message: message.clone(),
            }),
            None => Ok(VenvOutcome::Installed),
        };
        Box::pin(async move { answer })
    }
}
