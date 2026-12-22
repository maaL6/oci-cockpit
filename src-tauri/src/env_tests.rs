use super::*;
use crate::runner::fake::FakeRunner;

const GIT: &str = "docker exec -w /workspaces/owork owork_devcontainer-owork_devcontainer-1 git";
const PGREP: &str = "docker exec owork_devcontainer-owork_devcontainer-1 pgrep";

fn git(command: &str) -> String {
    format!("{GIT} {command}")
}

fn up() -> FakeRunner {
    FakeRunner::new().on("docker version", 0, "29").on("docker inspect", 0, "true\n")
}

#[test]
fn branches_merge_local_and_remote() {
    let refs = "refs/heads/620-a\nrefs/heads/6202-b\nrefs/remotes/origin/6202-b\nrefs/remotes/origin/HEAD\nrefs/heads/dev\n";
    let r = FakeRunner::new().on(&git("for-each-ref"), 0, refs);
    assert_eq!(branches(&r).unwrap(), ["620-a", "6202-b", "HEAD", "dev"]);
}

#[test]
fn status_when_docker_down() {
    let r = FakeRunner::new().on("docker version", 1, "Cannot connect to the Docker daemon");
    let s = status(&r);
    assert!(!s.docker && !s.container && !s.app && s.git.is_none());
    assert!(!r.called("docker exec"));
}

#[test]
fn dirty_lists_untracked_too() {
    let r = FakeRunner::new().on(&git("branch --show-current"), 0, "6202-b\n").on(
        &git("--no-optional-locks status"),
        0,
        " M server/a.js\n?? notes.txt\n",
    );
    let g = git_state(&r).unwrap();
    assert_eq!((g.branch.as_str(), g.dirty), ("6202-b", vec![" M server/a.js".to_string(), "?? notes.txt".into()]));
}

#[test]
fn detached_head_has_empty_branch() {
    let r = FakeRunner::new().on(&git("branch --show-current"), 0, "\n").on(&git("--no-optional-locks status"), 0, "");
    let g = git_state(&r).unwrap();
    assert!(g.branch.is_empty() && g.dirty.is_empty());
}

#[test]
fn ensure_container_starts_stopped_one() {
    let r = FakeRunner::new().on("docker version", 0, "29").on("docker inspect", 0, "false\n").on("docker start", 0, "");
    assert!(ensure_container(&r).unwrap());
    assert!(r.called("docker start owork_devcontainer-owork_devcontainer-1"));
}

#[test]
fn ensure_container_leaves_running_one() {
    let r = up();
    assert!(!ensure_container(&r).unwrap());
    assert!(!r.called("docker start"));
}

#[test]
fn docker_down_error_says_open_docker() {
    let r = FakeRunner::new().on("docker version", 1, "Cannot connect");
    assert!(ensure_container(&r).unwrap_err().message.contains("Open Docker"));
}

#[test]
fn pull_skipped_without_remote_branch() {
    let r = FakeRunner::new().on(&git("rev-parse"), 1, "");
    assert!(!pull(&r, "6202-b").unwrap());
    assert!(!r.called(" pull "));
}

#[test]
fn pull_uses_gh_credentials() {
    let r = FakeRunner::new().on(&git("rev-parse"), 0, "abc").on(&git("-c"), 0, "");
    assert!(pull(&r, "6202-b").unwrap());
    let call = r.calls().pop().unwrap();
    assert!(call.contains("credential.helper=!gh auth git-credential"));
    assert!(call.ends_with("pull --ff-only origin 6202-b"));
}

#[test]
fn app_process_detected_while_not_answering() {
    let r = up().on(PGREP, 0, "2322\n").on("curl", 7, "000").on(&git("branch"), 0, "dev").on(
        &git("--no-optional-locks status"),
        0,
        "",
    );
    assert!(app_process_running(&r).unwrap());
    assert!(!status(&r).app);
}

#[test]
fn app_process_absent_is_not_an_error() {
    assert!(!app_process_running(&FakeRunner::new().on(PGREP, 1, "")).unwrap());
}

#[test]
fn pull_accepts_a_branch_deleted_on_github() {
    let r = FakeRunner::new().on(&git("rev-parse"), 0, "abc").on(&git("-c"), 1, "fatal: couldn't find remote ref 6202-b");
    assert!(!pull(&r, "6202-b").unwrap());
}
