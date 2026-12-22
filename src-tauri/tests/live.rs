//! Read-only checks against the real GitHub board and dev container. Run by hand:
//! `cargo test --test live -- --ignored --nocapture`
use cockpit_lib::{env, runner::SystemRunner, tickets};

#[test]
#[ignore]
fn live_list() {
    let (r, missing) = SystemRunner::detect();
    assert!(missing.is_empty(), "missing: {missing:?}");
    for s in tickets::sections(tickets::list_mine(&r).unwrap()) {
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
