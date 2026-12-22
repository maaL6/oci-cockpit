use super::*;
use crate::runner::fake::FakeRunner;
use crate::tickets::Ticket;

pub const LIST: &str = "tmux -L cockpit -f /c/tmux.conf list-panes";
pub const NEW: &str = "tmux -L cockpit -f /c/tmux.conf new-session";
const KILL: &str = "tmux -L cockpit -f /c/tmux.conf kill-session";

pub fn launch(env: &[(String, String)]) -> Launch<'_> {
    Launch {
        claude: Path::new("/bin/claude"),
        dir: Path::new("/home/me"),
        home: Path::new("/home/me"),
        env,
        conf: Path::new("/c/tmux.conf"),
    }
}

fn store() -> (tempfile::TempDir, SessionStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::open(dir.path());
    (dir, store)
}

/// A home folder where Claude has a conversation with this id.
fn home_with(id: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().join(".claude/projects/-home-me");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join(format!("{id}.jsonl")), "{}").unwrap();
    home
}

fn ticket(mine: bool, status: &str) -> Ticket {
    Ticket { number: 6202, title: "t".into(), status: Some(status.into()), mine, item_id: None, prs: vec![], free: false, linked: vec![] }
}

#[test]
fn attach_uses_exact_name() {
    let args = attach_args(Path::new("/c/tmux.conf"), 620);
    assert_eq!(args.last().unwrap(), "=owork-620");
    assert_eq!(args[0], "-u");
}

#[test]
fn live_reads_dead_and_alive_and_ignores_other_names() {
    let r = FakeRunner::new().on(LIST, 0, "owork-6202 0\nowork-620 1\nprobe 0\n");
    assert_eq!(live(&r, Path::new("/c/tmux.conf")).unwrap(), [(6202, false), (620, true)]);
}

#[test]
fn no_tmux_server_means_no_session() {
    for message in [
        "no server running on /private/tmp/tmux-501/cockpit",
        "error connecting to /private/tmp/tmux-501/cockpit (No such file or directory)",
    ] {
        assert!(live(&FakeRunner::new().on(LIST, 1, message), Path::new("/c/tmux.conf")).unwrap().is_empty());
    }
}

#[test]
fn open_live_session_does_nothing() {
    let (_d, s) = store();
    let r = FakeRunner::new().on(LIST, 0, "owork-6202 0\n");
    open(&r, &s, &launch(&[]), 6202, "p", false).unwrap();
    assert!(!r.called("new-session"));
}

#[test]
fn open_new_stores_id_and_passes_prompt() {
    let (_d, s) = store();
    let env = [("PATH".to_string(), "/x:/y".to_string())];
    let r = FakeRunner::new().on(LIST, 1, "no server running").on(NEW, 0, "");
    open(&r, &s, &launch(&env), 6202, "Đọc ticket #6202", false).unwrap();
    let (call, id) = (r.calls().pop().unwrap(), s.get(6202).unwrap());
    assert!(call.contains("-s owork-6202") && call.contains("-c /home/me") && call.contains("-e PATH=/x:/y"));
    assert!(call.contains(&format!("--session-id {id}")));
    assert!(call.ends_with("Đọc ticket #6202"));
}

#[test]
fn failed_launch_keeps_the_previous_session_id() {
    let (_d, s) = store();
    s.set(6202, "old").unwrap();
    let r = FakeRunner::new().on(LIST, 1, "no server running").on(NEW, 1, "boom");
    assert!(open(&r, &s, &launch(&[]), 6202, "p", true).is_err());
    assert_eq!(s.get(6202).as_deref(), Some("old"));
}

#[test]
fn open_known_session_resumes() {
    let (_d, s) = store();
    s.set(6202, "abc").unwrap();
    let home = home_with("abc");
    let l = Launch { home: home.path(), ..launch(&[]) };
    let r = FakeRunner::new().on(LIST, 0, "").on(NEW, 0, "");
    assert_eq!(state(&r, &s, l.conf, l.home, 6202).unwrap(), SessionState::Resumable);
    open(&r, &s, &l, 6202, "the prompt", false).unwrap();
    assert!(r.called("--resume abc"));
    assert!(!r.called("the prompt"));
}

#[test]
fn dead_session_is_replaced_by_resume_or_fresh() {
    for (fresh, expected) in [(false, "--resume abc"), (true, "--session-id")] {
        let (_d, s) = store();
        s.set(6202, "abc").unwrap();
        let home = home_with("abc");
        let r = FakeRunner::new().on(LIST, 0, "owork-6202 1\n").on(KILL, 0, "").on(NEW, 0, "");
        open(&r, &s, &Launch { home: home.path(), ..launch(&[]) }, 6202, "p", fresh).unwrap();
        assert!(r.called("kill-session -t =owork-6202"));
        assert!(r.called(expected));
    }
}

#[test]
fn fresh_refuses_live_session() {
    let (_d, s) = store();
    let r = FakeRunner::new().on(LIST, 0, "owork-6202 0\n");
    assert!(open(&r, &s, &launch(&[]), 6202, "p", true).is_err());
    assert!(!r.called("kill-session"));
}

#[test]
fn never_skips_permissions() {
    let source = include_str!("sessions.rs");
    assert!(!source.contains("dangerously") && !source.contains("bypassPermissions"));
}

#[test]
fn prompt_selection() {
    let cfg =
        Config { prompt_dev: "dev {number}".into(), prompt_ko: "ko {number}".into(), prompt_review: "review {number}".into() };
    assert_eq!(prompt_for(&cfg, &ticket(true, "🥊 To check KO")), "ko 6202");
    assert_eq!(prompt_for(&cfg, &ticket(true, "🏃 In progress")), "dev 6202");
    assert_eq!(prompt_for(&cfg, &ticket(true, "👤👤 Pair review")), "review 6202");
    assert_eq!(prompt_for(&cfg, &ticket(false, "🥊 To check KO")), "review 6202");
}

/// Claude was closed before the first message (for example at "Trust this folder?"): nothing to resume.
#[test]
fn session_without_conversation_starts_again_with_the_prompt() {
    let (_d, s) = store();
    s.set(6202, "abc").unwrap();
    let home = home_with("another");
    let l = Launch { home: home.path(), ..launch(&[]) };
    let r = FakeRunner::new().on(LIST, 0, "").on(NEW, 0, "");
    assert_eq!(state(&r, &s, l.conf, l.home, 6202).unwrap(), SessionState::None);
    open(&r, &s, &l, 6202, "the prompt", false).unwrap();
    assert!(r.called("the prompt") && !r.called("--resume"));
}

#[test]
fn a_ticket_free_to_take_gets_the_development_prompt() {
    let cfg = Config { prompt_dev: "dev {number}".into(), prompt_ko: "ko".into(), prompt_review: "review".into() };
    let free = Ticket { free: true, ..ticket(false, "🎁 Anybody can take") };
    assert_eq!(prompt_for(&cfg, &free), "dev 6202");
    assert_eq!(prompt_for(&cfg, &Ticket { free: true, ..ticket(false, "👤👤 Pair review") }), "review");
}
