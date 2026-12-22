//! Claude Code sessions, one per ticket, kept alive by a tmux server of their own (`tmux -L cockpit`).
use crate::config::{Config, SessionStore};
use crate::runner::{run_ok, CmdError, Runner, Tool};
use crate::tickets::{Ticket, PAIR_REVIEW, TO_CHECK_KO};
use serde::Serialize;
use std::path::Path;

pub const TMUX_CONF: &str = include_str!("../tmux.conf");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    None,
    Live,
    /// Claude stopped with an error; its last screen is still readable.
    Dead,
    /// Not running, but the conversation is known.
    Resumable,
}

pub struct Launch<'a> {
    pub claude: &'a Path,
    /// Where Claude starts. The app uses the home folder: that is where its O'Work memory lives.
    pub dir: &'a Path,
    /// Where Claude keeps its conversations (`.claude`).
    pub home: &'a Path,
    pub env: &'a [(String, String)],
    pub conf: &'a Path,
}

fn name(number: u32) -> String {
    format!("owork-{number}")
}

/// `=` asks tmux for the exact name: without it, `owork-620` also finds `owork-6202`.
fn target(number: u32) -> String {
    format!("={}", name(number))
}

fn tmux(r: &dyn Runner, conf: &Path, args: &[&str]) -> Result<String, CmdError> {
    let conf = conf.to_string_lossy();
    run_ok(r, Tool::Tmux, &[&["-L", "cockpit", "-f", &conf], args].concat())
}

/// Running sessions as (ticket, crashed).
pub fn live(r: &dyn Runner, conf: &Path) -> Result<Vec<(u32, bool)>, CmdError> {
    let out = match tmux(r, conf, &["list-panes", "-a", "-F", "#{session_name} #{pane_dead}"]) {
        Err(e) if e.message.contains("no server running") || e.message.contains("error connecting") => return Ok(vec![]),
        other => other?,
    };
    Ok(out
        .lines()
        .filter_map(|line| {
            let (name, dead) = line.split_once(' ')?;
            Some((name.strip_prefix("owork-")?.parse().ok()?, dead.trim() == "1"))
        })
        .collect())
}

/// The ticket's conversation, if Claude wrote one: it only does after the first message.
pub fn conversation(store: &SessionStore, home: &Path, number: u32) -> Option<String> {
    let id = store.get(number)?;
    let projects = std::fs::read_dir(home.join(".claude/projects")).ok()?;
    projects.flatten().any(|p| p.path().join(format!("{id}.jsonl")).is_file()).then_some(id)
}

pub fn state(r: &dyn Runner, store: &SessionStore, conf: &Path, home: &Path, number: u32) -> Result<SessionState, CmdError> {
    let found = live(r, conf)?.into_iter().find(|(n, _)| *n == number);
    Ok(match found {
        Some((_, false)) => SessionState::Live,
        Some((_, true)) => SessionState::Dead,
        None if conversation(store, home, number).is_some() => SessionState::Resumable,
        None => SessionState::None,
    })
}

pub fn prompt_for(cfg: &Config, ticket: &Ticket) -> String {
    let template = match ticket.status.as_deref() {
        _ if ticket.can_be_taken() => &cfg.prompt_dev,
        _ if !ticket.mine => &cfg.prompt_review,
        Some(PAIR_REVIEW) => &cfg.prompt_review,
        Some(TO_CHECK_KO) => &cfg.prompt_ko,
        _ => &cfg.prompt_dev,
    };
    template.replace("{number}", &ticket.number.to_string())
}

/// Makes sure the ticket has a running session: keeps it, resumes the known conversation, or starts a
/// new one with `prompt`. `fresh` asks for a new conversation and is refused while one is running.
pub fn open(r: &dyn Runner, store: &SessionStore, l: &Launch, number: u32, prompt: &str, fresh: bool) -> Result<(), CmdError> {
    let state = state(r, store, l.conf, l.home, number)?;
    match state {
        SessionState::Live if fresh => {
            return Err(CmdError::new(name(number), "A session is still running for this ticket. Leave it with /exit first."));
        }
        SessionState::Live => return Ok(()),
        SessionState::Dead => {
            tmux(r, l.conf, &["kill-session", "-t", &target(number)])?;
        }
        _ => {}
    }

    let (name, dir, claude) = (name(number), l.dir.to_string_lossy(), l.claude.to_string_lossy());
    let env: Vec<String> = l.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    // Separate arguments: tmux then runs Claude directly, without a shell.
    let mut args = vec!["new-session", "-d", "-s", &name, "-x", "120", "-y", "40", "-c", &dir];
    env.iter().for_each(|e| args.extend(["-e", e.as_str()]));
    args.push(&claude);

    let known = conversation(store, l.home, number).filter(|_| !fresh);
    let id = known.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    match known {
        Some(_) => args.extend(["--resume", &id]),
        None => args.extend(["--session-id", &id, "--name", &name, prompt]),
    }
    tmux(r, l.conf, &args)?;
    store.set(number, &id).map_err(|e| CmdError::new("sessions.json", e))
}

/// Arguments of the tmux client shown in the window.
pub fn attach_args(conf: &Path, number: u32) -> Vec<String> {
    let conf = conf.to_string_lossy().into_owned();
    ["-u", "-L", "cockpit", "-f", &conf, "attach-session", "-t", &target(number)].map(String::from).to_vec()
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
pub mod tests;
