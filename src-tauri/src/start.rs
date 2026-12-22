//! The "Start" button: container, branch, application, status, Claude.
//!
//! `start` can be called again from the top at any time. When it needs a decision it changes nothing and
//! returns the question; the UI calls it again with the answer.
use crate::config::{Config, SessionStore};
use crate::env;
use crate::runner::{CmdError, Runner};
use crate::sessions::{self, Launch};
use crate::tickets::{self, StatusChange, Ticket, ANYBODY, IN_PROGRESS, TODO, TO_CHECK_KO};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
pub struct StartRequest {
    pub number: u32,
    /// The effects written on the button that was pressed; nothing else may happen on GitHub.
    pub shown: Vec<String>,
    pub branch: Option<String>,
    #[serde(default)]
    pub allow_other_sessions: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StartOutcome {
    Ready,
    /// The branch must change but there is uncommitted work.
    Dirty {
        files: Vec<String>,
    },
    /// The branch must change while Claude works on other tickets in the same folder.
    OtherSessions {
        numbers: Vec<u32>,
    },
    ChooseBranch {
        branches: Vec<String>,
    },
    /// Someone else's ticket, without a branch.
    NoBranch,
    /// The ticket changed on GitHub: Start would now do more than its button said.
    Changed {
        label: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Container,
    Branch,
    App,
    Status,
    Claude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Running,
    Done,
    Skipped,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub struct StepEvent {
    pub step: Step,
    pub state: StepState,
    pub note: String,
}

type Note = (StepState, String);

fn done(note: impl Into<String>) -> Note {
    (StepState::Done, note.into())
}

fn skipped(note: impl Into<String>) -> Note {
    (StepState::Skipped, note.into())
}

fn becomes_mine(ticket: &Ticket) -> bool {
    ticket.mine || ticket.can_be_taken()
}

fn moves_to_in_progress(ticket: &Ticket) -> bool {
    becomes_mine(ticket) && matches!(ticket.status.as_deref(), Some(TODO | TO_CHECK_KO | ANYBODY))
}

/// What Start would change on GitHub.
pub fn effects(ticket: &Ticket, has_branch: bool) -> Vec<&'static str> {
    let all = [
        (ticket.can_be_taken(), "assign to me"),
        (becomes_mine(ticket) && !has_branch, "create branch"),
        (moves_to_in_progress(ticket), "→ In progress"),
    ];
    all.into_iter().filter(|(on, _)| *on).map(|(_, effect)| effect).collect()
}

pub fn label(effects: &[&str]) -> String {
    if effects.is_empty() {
        "Start".into()
    } else {
        format!("Start ({})", effects.join(", "))
    }
}

enum Branch {
    Ready { switched: bool, note: String },
    Ask(StartOutcome),
}

fn prepare_branch(r: &dyn Runner, l: &Launch, req: &StartRequest, ticket: &Ticket) -> Result<Branch, CmdError> {
    env::fetch(r)?;
    let git = env::git_state(r)?;
    let found = ticket.own_branches(&env::branches(r)?);
    let effects = effects(ticket, !found.is_empty());
    if effects.iter().any(|e| !req.shown.iter().any(|s| s == e)) {
        return Ok(Branch::Ask(StartOutcome::Changed { label: label(&effects) }));
    }

    // `None` = to be created.
    let wanted = match &req.branch {
        Some(b) if found.contains(b) => Some(b.clone()),
        Some(b) => return Err(CmdError::new("branch", format!("{b} does not belong to #{}", req.number))),
        None if found.contains(&git.branch) => Some(git.branch.clone()),
        None => match found.as_slice() {
            [] if !becomes_mine(ticket) => return Ok(Branch::Ask(StartOutcome::NoBranch)),
            [] => None,
            [only] => Some(only.clone()),
            _ => return Ok(Branch::Ask(StartOutcome::ChooseBranch { branches: found })),
        },
    };

    if wanted.as_ref() == Some(&git.branch) {
        take(r, ticket)?;
        if !git.dirty.is_empty() {
            return Ok(Branch::Ready { switched: false, note: "Uncommitted changes, pull skipped".into() });
        }
        env::pull(r, &git.branch)?;
        return Ok(Branch::Ready { switched: false, note: git.branch });
    }

    // From here the folder changes branch: every check comes before the first write.
    if !git.dirty.is_empty() {
        return Ok(Branch::Ask(StartOutcome::Dirty { files: git.dirty }));
    }
    let others: Vec<u32> =
        sessions::live(r, l.conf)?.into_iter().filter(|(n, dead)| *n != req.number && !dead).map(|(n, _)| n).collect();
    if !others.is_empty() && !req.allow_other_sessions {
        return Ok(Branch::Ask(StartOutcome::OtherSessions { numbers: others }));
    }

    take(r, ticket)?;
    let (branch, created) = match wanted {
        Some(branch) => (branch, false),
        None => {
            let branch = tickets::create_branch(r, req.number)?;
            env::fetch(r)?;
            (branch, true)
        }
    };
    env::switch(r, &branch)?;
    env::pull(r, &branch)?;
    Ok(Branch::Ready { switched: true, note: if created { format!("Created {branch}") } else { branch } })
}

fn take(r: &dyn Runner, ticket: &Ticket) -> Result<(), CmdError> {
    if ticket.can_be_taken() {
        tickets::assign_to_me(r, ticket.number)?;
    }
    Ok(())
}

fn prepare_app(r: &dyn Runner, switched: bool) -> Result<Note, CmdError> {
    if !env::app_process_running(r)? {
        env::start_app(r)?;
        return Ok(done("Starting in the background, this takes a few minutes"));
    }
    if !switched {
        return Ok(skipped("Already running"));
    }
    match env::restart_app(r) {
        Ok(()) => Ok(done("Restarted on this branch")),
        // startdev is running but has not created its containers yet: they will start on this branch.
        Err(e) if e.message.contains("No such container") => Ok(skipped("Still starting")),
        Err(e) => Err(e),
    }
}

fn update_status(r: &dyn Runner, ticket: &Ticket) -> Result<Note, CmdError> {
    if !moves_to_in_progress(ticket) {
        return Ok(skipped("Unchanged"));
    }
    Ok(match tickets::set_status(r, ticket.number, ticket.status.as_deref(), IN_PROGRESS)? {
        StatusChange::Changed => done(IN_PROGRESS),
        StatusChange::Conflict { current } => {
            skipped(format!("Someone moved it to {}", current.as_deref().unwrap_or("no status")))
        }
    })
}

pub fn start(
    r: &dyn Runner,
    store: &SessionStore,
    cfg: &Config,
    l: &Launch,
    req: &StartRequest,
    on: &mut dyn FnMut(StepEvent),
) -> Result<StartOutcome, CmdError> {
    let mut step = |step: Step, work: &mut dyn FnMut() -> Result<Option<Note>, CmdError>| {
        on(StepEvent { step, state: StepState::Running, note: String::new() });
        let result = work();
        match &result {
            Ok(Some((state, note))) => on(StepEvent { step, state: *state, note: note.clone() }),
            Ok(None) => {}
            Err(e) => on(StepEvent { step, state: StepState::Failed, note: e.message.clone() }),
        }
        result.map(drop)
    };

    let mut ticket = None;
    step(Step::Container, &mut || {
        ticket = Some(tickets::get(r, req.number)?);
        Ok(Some(if env::ensure_container(r)? { done("Started") } else { skipped("Already running") }))
    })?;
    let ticket = ticket.expect("read in the first step");
    // Chosen now: the status is about to change.
    let prompt = sessions::prompt_for(cfg, &ticket);

    let (mut switched, mut question) = (false, None);
    step(Step::Branch, &mut || {
        Ok(match prepare_branch(r, l, req, &ticket)? {
            Branch::Ready { switched: s, note } => {
                switched = s;
                Some(done(note))
            }
            Branch::Ask(outcome) => {
                question = Some(outcome);
                None
            }
        })
    })?;
    if let Some(outcome) = question {
        return Ok(outcome);
    }

    step(Step::App, &mut || prepare_app(r, switched).map(Some))?;
    step(Step::Status, &mut || update_status(r, &ticket).map(Some))?;
    step(Step::Claude, &mut || {
        sessions::open(r, store, l, req.number, &prompt, false)?;
        Ok(Some(done("")))
    })?;
    Ok(StartOutcome::Ready)
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
