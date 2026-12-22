//! Read-only checks against the real GitHub board and dev container. Run by hand:
//! `cargo test --test live -- --ignored --nocapture`
use cockpit_lib::{env, runner::SystemRunner, tickets};

#[test]
#[ignore]
fn live_list() {
    let (r, missing) = SystemRunner::detect();
    assert!(missing.is_empty(), "missing: {missing:?}");
    for s in tickets::sections(tickets::list_board(&r).unwrap()) {
        let numbers: Vec<_> = s.tickets.iter().map(|t| (t.number, t.prs.iter().map(|p| p.number).collect::<Vec<_>>())).collect();
        println!("{} primary={} {numbers:?}", s.status, s.primary);
    }
    assert!(tickets::status_names(&r).unwrap().iter().any(|s| s == tickets::IN_PROGRESS));
}

#[test]
#[ignore]
fn live_status() {
    let (r, _) = SystemRunner::detect();
    println!("{:?}", env::status(&r));
    println!("app process: {:?}", env::app_process_running(&r));
}

/// Opens a real Claude session for a ticket number that does not exist, types in it, leaves, resumes.
#[test]
#[ignore]
fn live_session() {
    use cockpit_lib::config::SessionStore;
    use cockpit_lib::runner::Tool;
    use cockpit_lib::sessions::{self, Launch, SessionState};
    use cockpit_lib::term::{Spec, Terms};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const NUMBER: u32 = 999_999;
    let (r, _) = SystemRunner::detect();
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("tmux.conf");
    std::fs::write(&conf, sessions::TMUX_CONF).unwrap();
    let store = SessionStore::open(dir.path());
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
    // The app starts Claude in the home folder, where it asks to trust the folder every time. The answer is
    // the user's, so this test works in a folder that is already trusted: LIVE_DIR.
    let trusted = std::path::PathBuf::from(std::env::var("LIVE_DIR").expect("LIVE_DIR"));
    let launch = Launch { claude: r.program(Tool::Claude).unwrap(), dir: &trusted, home: &home, env: r.env(), conf: &conf };

    let (terms, seen) = (Terms::default(), Arc::new(Mutex::new(Vec::<u8>::new())));
    let attach = || {
        let (args, sink) = (sessions::attach_args(&conf, NUMBER), seen.clone());
        sink.lock().unwrap().clear();
        let spec = Spec { program: r.program(Tool::Tmux).unwrap(), args: &args, env: r.env(), cols: 120, rows: 40 };
        terms.open(spec, Box::new(move |b| sink.lock().unwrap().extend(b)), Box::new(|| {})).unwrap()
    };
    let wait = |needle: &str| {
        let end = Instant::now() + Duration::from_secs(40);
        while Instant::now() < end {
            if String::from_utf8_lossy(&seen.lock().unwrap()).contains(needle) {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("{needle:?} never appeared in:\n{}", String::from_utf8_lossy(&seen.lock().unwrap()));
    };
    let wait_state = |wanted: SessionState| {
        let end = Instant::now() + Duration::from_secs(20);
        while sessions::state(&r, &store, &conf, &home, NUMBER).unwrap() != wanted {
            assert!(Instant::now() < end, "never became {wanted:?}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };

    sessions::open(&r, &store, &launch, NUMBER, "Trả lời đúng một từ: SẴNSÀNG", false).unwrap();
    let id = attach();
    wait("SẴNSÀNG");
    std::thread::sleep(Duration::from_secs(6));
    terms.write(id, "chào bạn, ").unwrap();
    wait("chào bạn,");
    terms.close(id);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        sessions::state(&r, &store, &conf, &home, NUMBER).unwrap(),
        SessionState::Live,
        "closing the window keeps Claude alive"
    );

    let id = attach();
    wait("chào bạn,");
    for _ in 0..12 {
        terms.write(id, "\u{7f}").unwrap();
        std::thread::sleep(Duration::from_millis(40));
    }
    terms.write(id, "/exit").unwrap();
    std::thread::sleep(Duration::from_secs(1));
    terms.write(id, "\r").unwrap();
    wait_state(SessionState::Resumable);

    sessions::open(&r, &store, &launch, NUMBER, "", false).unwrap();
    let id = attach();
    wait("SẴNSÀNG");
    terms.close(id);
    println!("open, type, detach, reattach, exit, resume: ok");
}
