use super::*;
use crate::runner::fake::FakeRunner;
use crate::sessions::tests::{launch, LIST, NEW};
use crate::tickets::tests::{issue, issue_linked, one, OPTIONS, SET, STATUSES, TICKET};

const GIT: &str = "docker exec -w /workspaces/owork owork_devcontainer-owork_devcontainer-1 git";
const PGREP: &str = "docker exec owork_devcontainer-owork_devcontainer-1 pgrep";
const STARTDEV: &str = "docker exec -d";

struct World {
    status: &'static str,
    assignee: &'static str,
    current: &'static str,
    dirty: &'static str,
    refs: &'static str,
    pr: Option<&'static str>,
    linked: &'static [&'static str],
    sessions: &'static str,
    app: i32,
    pull: i32,
}

impl Default for World {
    fn default() -> Self {
        World {
            status: "🏃 In progress",
            assignee: "me",
            current: "dev",
            dirty: "",
            refs: "refs/heads/dev\nrefs/remotes/origin/6202-b\n",
            pr: None,
            linked: &[],
            sessions: "",
            app: 0,
            pull: 0,
        }
    }
}

impl World {
    fn runner(&self) -> FakeRunner {
        let git = |c: &str| format!("{GIT} {c}");
        let creds = "-c credential.helper= -c credential.helper=!gh auth git-credential";
        FakeRunner::new()
            .on(TICKET, 0, &one(&issue_linked(6202, Some(self.status), self.assignee, self.pr, self.linked)))
            .on("docker version", 0, "29")
            .on("docker inspect", 0, "true")
            .on(&git("branch --show-current"), 0, self.current)
            .on(&git("--no-optional-locks status"), 0, self.dirty)
            .on(&git(&format!("{creds} fetch")), 0, "")
            .on(&git("for-each-ref"), 0, self.refs)
            .on(LIST, 0, self.sessions)
            .on(&git("switch"), 0, "")
            .on(&git("rev-parse"), 0, "abc")
            .on(
                &git(&format!("{creds} pull")),
                self.pull,
                if self.pull == 0 { "" } else { "fatal: Not possible to fast-forward, aborting." },
            )
            .on(PGREP, self.app, "")
            .on(NEW, 0, "")
    }
}

type Events = Vec<(Step, StepState, String)>;

fn go(r: &FakeRunner, req: StartRequest) -> (Result<StartOutcome, CmdError>, Events) {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::open(dir.path());
    let cfg =
        Config { prompt_dev: "DEV {number}".into(), prompt_ko: "KO {number}".into(), prompt_review: "REVIEW {number}".into() };
    let mut events = vec![];
    let out = start(r, &store, &cfg, &launch(&[]), &req, &mut |e| {
        if e.state != StepState::Running {
            events.push((e.step, e.state, e.note));
        }
    });
    (out, events)
}

fn plain() -> StartRequest {
    let shown = ["assign to me", "create branch", "→ In progress"].map(String::from).to_vec();
    StartRequest { number: 6202, shown, branch: None, allow_other_sessions: false }
}

fn no_writes(r: &FakeRunner) {
    for part in ["git switch", " pull ", "develop 6202", "issue edit", "mutation", "docker restart", "new-session", "startdev"] {
        assert!(!r.called(part), "{part} should not run: {:?}", r.calls());
    }
}

#[test]
fn happy_path_existing_branch() {
    let r = World::default().runner().on("docker restart", 0, "");
    let (out, events) = go(&r, plain());
    assert_eq!(out.unwrap(), StartOutcome::Ready);
    assert_eq!(
        events.iter().map(|e| e.0).collect::<Vec<_>>(),
        [Step::Container, Step::Branch, Step::App, Step::Status, Step::Claude]
    );
    assert!(r.called("git switch 6202-b") && r.called("pull --ff-only origin 6202-b") && r.called("DEV 6202"));
}

#[test]
fn dirty_blocks_before_any_write() {
    let r = World { dirty: " M a.js\n", ..World::default() }.runner();
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Dirty { files: vec![" M a.js".into()] });
    no_writes(&r);
}

#[test]
fn dirty_blocks_before_creating_a_branch() {
    let r = World { dirty: " M a.js\n", refs: "refs/heads/dev\n", ..World::default() }.runner();
    assert!(matches!(go(&r, plain()).0.unwrap(), StartOutcome::Dirty { .. }));
    no_writes(&r);
}

#[test]
fn dirty_on_same_branch_continues_without_pull() {
    let r = World { current: "6202-b", dirty: " M a.js\n", ..World::default() }.runner();
    let (out, events) = go(&r, plain());
    assert_eq!(out.unwrap(), StartOutcome::Ready);
    assert!(events.contains(&(Step::Branch, StepState::Done, "Uncommitted changes, pull skipped".into())));
    assert!(!r.called(" pull ") && !r.called("git switch"));
}

#[test]
fn other_live_session_needs_confirmation() {
    let world = World { sessions: "owork-620 0\nowork-7 1\nowork-6202 0\n", ..World::default() };
    let r = world.runner();
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::OtherSessions { numbers: vec![620] });
    no_writes(&r);
    let r = world.runner().on("docker restart", 0, "");
    assert_eq!(go(&r, StartRequest { allow_other_sessions: true, ..plain() }).0.unwrap(), StartOutcome::Ready);
}

#[test]
fn other_sessions_do_not_matter_without_branch_change() {
    let r = World { current: "6202-b", sessions: "owork-620 0\n", ..World::default() }.runner();
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
}

#[test]
fn creates_linked_branch_for_my_ticket() {
    let r = World { refs: "refs/heads/dev\n", ..World::default() }
        .runner()
        .on("gh issue develop 6202", 0, "github.com/owork-oci/owork/tree/6202-new\n")
        .on("docker restart", 0, "");
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
    let calls = r.calls();
    let at = |part: &str| calls.iter().rposition(|c| c.contains(part)).unwrap_or_else(|| panic!("{part}"));
    assert!(at("develop 6202") < at("fetch origin") && at("fetch origin") < at("git switch 6202-new"));
}

#[test]
fn never_creates_branch_for_others() {
    let r = World { refs: "refs/heads/dev\n", assignee: "other", ..World::default() }.runner();
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::NoBranch);
    no_writes(&r);
}

#[test]
fn several_branches_asks() {
    let world = World {
        refs: "refs/heads/6202-a\nrefs/remotes/origin/6202-b\nrefs/remotes/origin/feature-x\n", linked: &["feature-x", "6202-a"],
        ..World::default()
    };
    let r = world.runner();
    let branches = vec!["6202-a".to_string(), "6202-b".into(), "feature-x".into()];
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::ChooseBranch { branches });
    no_writes(&r);
    let r = world.runner().on("docker restart", 0, "");
    assert_eq!(go(&r, StartRequest { branch: Some("feature-x".into()), ..plain() }).0.unwrap(), StartOutcome::Ready);
    assert!(r.called("git switch feature-x"));
}

#[test]
fn chosen_branch_must_be_a_candidate() {
    let r = World::default().runner();
    assert!(go(&r, StartRequest { branch: Some("--force".into()), ..plain() }).0.is_err());
    no_writes(&r);
}

#[test]
fn todo_and_ko_move_to_in_progress() {
    for (status, prompt) in [("▶ Todo", "DEV 6202"), ("🥊 To check KO", "KO 6202")] {
        let r = World { status, current: "6202-b", ..World::default() }
            .runner()
            .on(TICKET, 0, &one(&issue(6202, Some(status), "me", None)))
            .on(TICKET, 0, &one(&issue(6202, Some("🏃 In progress"), "me", None)))
            .on(OPTIONS, 0, STATUSES)
            .on(SET, 0, "{}");
        assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
        assert!(r.called("option=o3"));
        assert!(r.called(prompt), "the prompt follows the status before the change");
    }
}

#[test]
fn other_statuses_and_other_people_are_untouched() {
    for (status, assignee) in [("🎩 PO check", "me"), ("▶ Todo", "other"), ("🥊 To check KO", "other")] {
        let r = World { status, assignee, current: "6202-b", ..World::default() }.runner();
        assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
        assert!(!r.called("mutation"));
    }
}

#[test]
fn status_conflict_continues() {
    let r = World { status: "▶ Todo", current: "6202-b", ..World::default() }.runner().on(
        TICKET,
        0,
        &one(&issue(6202, Some("🔍 To check"), "me", None)),
    );
    let (out, events) = go(&r, plain());
    assert_eq!(out.unwrap(), StartOutcome::Ready);
    assert!(events.contains(&(Step::Status, StepState::Skipped, "Someone moved it to 🔍 To check".into())));
    assert!(!r.called("mutation"));
}

#[test]
fn booting_app_is_not_started_twice() {
    let r = World { current: "6202-b", app: 0, ..World::default() }.runner();
    go(&r, plain()).0.unwrap();
    assert!(!r.called("startdev") && !r.called("docker restart"));
}

#[test]
fn stopped_app_is_started_not_restarted() {
    let r = World { app: 1, ..World::default() }.runner().on(STARTDEV, 0, "");
    go(&r, plain()).0.unwrap();
    assert!(r.called("npm run startdev") && !r.called("docker restart"));
}

#[test]
fn branch_change_while_app_containers_do_not_exist_yet() {
    let r = World::default().runner().on("docker restart", 1, "Error response from daemon: No such container: owork-server-1");
    let (out, events) = go(&r, plain());
    assert_eq!(out.unwrap(), StartOutcome::Ready);
    assert!(events.iter().any(|e| e.0 == Step::App && e.1 == StepState::Skipped));
}

#[test]
fn failed_step_reports_and_stops() {
    let r = World { pull: 1, ..World::default() }.runner();
    let (out, events) = go(&r, plain());
    assert!(out.is_err());
    assert_eq!(
        events.last().unwrap(),
        &(Step::Branch, StepState::Failed, "fatal: Not possible to fast-forward, aborting.".into())
    );
    assert!(!r.called("new-session"));
}

#[test]
fn pull_request_branch_with_another_name_is_used() {
    let world = World { refs: "refs/remotes/origin/fix/rounding\n", pr: Some("fix/rounding"), ..World::default() };
    let r = world.runner().on("docker restart", 0, "");
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
    assert!(r.called("git switch fix/rounding") && !r.called("issue develop"));
}

#[test]
fn free_ticket_is_taken_after_every_check() {
    let free = || World { status: "🎁 Anybody can take", assignee: "", refs: "refs/heads/dev\n", ..World::default() };
    let r = World { dirty: " M a.js\n", ..free() }.runner();
    assert!(matches!(go(&r, plain()).0.unwrap(), StartOutcome::Dirty { .. }));
    no_writes(&r);

    let r = free()
        .runner()
        .on(TICKET, 0, &one(&issue(6202, Some("🎁 Anybody can take"), "me", None)))
        .on(TICKET, 0, &one(&issue(6202, Some("🏃 In progress"), "me", None)))
        .on("gh issue edit 6202", 0, "")
        .on("gh issue develop 6202", 0, "github.com/owork-oci/owork/tree/6202-new\n")
        .on("docker restart", 0, "")
        .on(OPTIONS, 0, STATUSES)
        .on(SET, 0, "{}");
    assert_eq!(go(&r, plain()).0.unwrap(), StartOutcome::Ready);
    let calls = r.calls();
    let at = |part: &str| calls.iter().position(|c| c.contains(part)).unwrap_or_else(|| panic!("{part}"));
    assert!(at("--add-assignee @me") < at("issue develop") && at("git switch 6202-new") < at("mutation"));
    assert!(r.called("DEV 6202"));
}

#[test]
fn an_effect_that_was_not_shown_stops_everything() {
    // The button read "Start" while the ticket was In progress; QA has moved it since.
    let r = World { status: "🥊 To check KO", current: "6202-b", ..World::default() }.runner();
    let out = go(&r, StartRequest { shown: vec![], ..plain() }).0.unwrap();
    assert_eq!(out, StartOutcome::Changed { label: "Start (→ In progress)".into() });
    no_writes(&r);
}

#[test]
fn labels() {
    let label = |status: &str, assignee: &str, has_branch| {
        let r = FakeRunner::new().on(TICKET, 0, &one(&issue(1, Some(status), assignee, None)));
        label(&effects(&tickets::get(&r, 1).unwrap(), has_branch))
    };
    assert_eq!(label("▶ Todo", "me", false), "Start (create branch, → In progress)");
    assert_eq!(label("🥊 To check KO", "me", true), "Start (→ In progress)");
    assert_eq!(label("🎩 PO check", "me", false), "Start (create branch)");
    assert_eq!(label("🏃 In progress", "me", true), "Start");
    assert_eq!(label("▶ Todo", "other", false), "Start");
    assert_eq!(label("🎁 Anybody can take", "", false), "Start (assign to me, create branch, → In progress)");
    assert_eq!(label("🎁 Anybody can take", "me", true), "Start (→ In progress)");
    assert_eq!(label("🎁 Anybody can take", "other", false), "Start");
}
