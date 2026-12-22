//! The O'Work environment: the dev container, git inside it, and the running application.
use crate::runner::{run_ok, run_ok_for, CmdError, Runner, Tool};
use serde::Serialize;
use std::time::Duration;

const CONTAINER: &str = "owork_devcontainer-owork_devcontainer-1";
const REPO_DIR: &str = "/workspaces/owork";
pub const APP_URL: &str = "http://localhost:3300/?dbName=testingdb";
const SHORT: Duration = Duration::from_secs(10);
const NETWORK: Duration = Duration::from_secs(180);
/// VS Code's helper comes first in the container and fails outside VS Code: the empty value drops it.
const CREDENTIALS: [&str; 4] = ["-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential"];

#[derive(Clone, Debug, Serialize)]
pub struct GitState {
    /// Empty when no branch is checked out.
    pub branch: String,
    /// Lines of `git status --porcelain`, untracked files included.
    pub dirty: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct EnvStatus {
    pub docker: bool,
    pub container: bool,
    pub app: bool,
    pub git: Option<GitState>,
}

fn git_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [&["exec", "-w", REPO_DIR, CONTAINER, "git"], args].concat()
}

fn git(r: &dyn Runner, args: &[&str]) -> Result<String, CmdError> {
    run_ok(r, Tool::Docker, &git_args(args))
}

fn docker_up(r: &dyn Runner) -> bool {
    r.run(Tool::Docker, &["version", "--format", "{{.Server.Version}}"], SHORT).is_ok_and(|o| o.code == 0)
}

fn container_running(r: &dyn Runner) -> Result<bool, CmdError> {
    Ok(run_ok(r, Tool::Docker, &["inspect", "-f", "{{.State.Running}}", CONTAINER])?.trim() == "true")
}

fn app_answers(r: &dyn Runner) -> bool {
    let args = ["-s", "-o", "/dev/null", "-m", "3", "-w", "%{http_code}", APP_URL];
    r.run(Tool::Curl, &args, SHORT).is_ok_and(|o| o.stdout.trim() == "200")
}

/// Never fails: what cannot be read is shown as off.
pub fn status(r: &dyn Runner) -> EnvStatus {
    if !docker_up(r) {
        return EnvStatus::default();
    }
    let container = container_running(r).unwrap_or(false);
    let git = if container { git_state(r).ok() } else { None };
    EnvStatus { docker: true, container, app: app_answers(r), git }
}

/// Returns true when the container had to be started.
pub fn ensure_container(r: &dyn Runner) -> Result<bool, CmdError> {
    if !docker_up(r) {
        return Err(CmdError::new("docker", "Docker is not running. Open Docker, then retry."));
    }
    if container_running(r)? {
        return Ok(false);
    }
    run_ok(r, Tool::Docker, &["start", CONTAINER])?;
    Ok(true)
}

pub fn git_state(r: &dyn Runner) -> Result<GitState, CmdError> {
    Ok(GitState {
        branch: git(r, &["branch", "--show-current"])?.trim().to_string(),
        // Read often, next to other sessions: must never hold the index lock.
        dirty: git(r, &["--no-optional-locks", "status", "--porcelain"])?
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
    })
}

pub fn fetch(r: &dyn Runner) -> Result<(), CmdError> {
    let args = [&CREDENTIALS[..], &["fetch", "origin"]].concat();
    run_ok_for(r, Tool::Docker, &git_args(&args), NETWORK).map(drop)
}

/// Every branch, local or on origin, without duplicates.
pub fn branches(r: &dyn Runner) -> Result<Vec<String>, CmdError> {
    let refs = git(r, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes/origin"])?;
    let mut out: Vec<String> = refs
        .lines()
        .filter_map(|l| l.strip_prefix("refs/heads/").or_else(|| l.strip_prefix("refs/remotes/origin/")))
        .map(String::from)
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// Plain `git switch`: git itself refuses when it would overwrite something.
pub fn switch(r: &dyn Runner, branch: &str) -> Result<(), CmdError> {
    git(r, &["switch", branch]).map(drop)
}

/// Returns false when the branch is not on origin: never pushed, or deleted there after a merge.
pub fn pull(r: &dyn Runner, branch: &str) -> Result<bool, CmdError> {
    let remote = format!("refs/remotes/origin/{branch}");
    if r.run(Tool::Docker, &git_args(&["rev-parse", "--verify", "--quiet", &remote]), SHORT)?.code != 0 {
        return Ok(false);
    }
    let args = [&CREDENTIALS[..], &["pull", "--ff-only", "origin", branch]].concat();
    match run_ok_for(r, Tool::Docker, &git_args(&args), NETWORK) {
        Ok(_) => Ok(true),
        Err(e) if e.message.contains("couldn't find remote ref") => Ok(false),
        Err(e) => Err(e),
    }
}

/// True as soon as `startdev` runs, even while the application is still booting.
pub fn app_process_running(r: &dyn Runner) -> Result<bool, CmdError> {
    let args = ["exec", CONTAINER, "pgrep", "-f", "concurrently -k"];
    let out = r.run(Tool::Docker, &args, SHORT)?;
    match out.code {
        0 => Ok(true),
        1 => Ok(false),
        code => Err(CmdError::new("pgrep", format!("exit code {code}: {}", out.stderr.trim()))),
    }
}

pub fn start_app(r: &dyn Runner) -> Result<(), CmdError> {
    let script = "npm run startdev > /tmp/startdev.log 2>&1";
    run_ok(r, Tool::Docker, &["exec", "-d", "-w", REPO_DIR, CONTAINER, "sh", "-c", script]).map(drop)
}

/// Makes the running application serve the branch that was just checked out.
pub fn restart_app(r: &dyn Runner) -> Result<(), CmdError> {
    run_ok(r, Tool::Docker, &["restart", "owork-server-1", "owork-scheduler-1"]).map(drop)
}

#[cfg(test)]
#[path = "env_tests.rs"]
pub mod tests;
