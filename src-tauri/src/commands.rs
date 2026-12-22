//! What the window may ask for. Every address and program is chosen here, never by the page.
use crate::config::{load_config, Config, SessionStore};
use crate::env::{self, EnvStatus};
use crate::runner::{run_ok, CmdError, SystemRunner, Tool};
use crate::sessions::{self, Launch, SessionState, TMUX_CONF};
use crate::start::{self, StartOutcome, StartRequest, StepEvent};
use crate::term::{Spec, Terms};
use crate::tickets::{self, Section, StatusChange, Ticket, REPO};
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;

pub struct Cockpit {
    runner: SystemRunner,
    missing: Vec<&'static str>,
    config: Config,
    config_error: Option<String>,
    store: SessionStore,
    home: PathBuf,
    tmux_conf: PathBuf,
    terms: Terms,
    starting: Mutex<()>,
}

impl Cockpit {
    pub fn new(config_dir: PathBuf, home: PathBuf) -> std::io::Result<Self> {
        let (runner, missing) = SystemRunner::detect();
        let (config, mut config_error) = match load_config(&config_dir) {
            Ok(config) => (config, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let tmux_conf = config_dir.join("tmux.conf");
        if let Err(e) = std::fs::write(&tmux_conf, TMUX_CONF) {
            config_error.get_or_insert(format!("{}: {e}", tmux_conf.display()));
        }
        Ok(Cockpit {
            runner,
            missing: missing.into_iter().map(Tool::name).collect(),
            config,
            config_error,
            store: SessionStore::open(&config_dir),
            home,
            tmux_conf,
            terms: Terms::default(),
            starting: Mutex::new(()),
        })
    }

    fn launch(&self) -> Result<Launch<'_>, CmdError> {
        let claude = self.runner.program(Tool::Claude).ok_or_else(|| CmdError::new("claude", "not installed"))?;
        Ok(Launch { claude, dir: &self.home, home: &self.home, env: self.runner.env(), conf: &self.tmux_conf })
    }
}

type Answer<T> = Result<T, CmdError>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Boot {
    missing: Vec<&'static str>,
    config_error: Option<String>,
}

#[derive(Serialize)]
pub struct Detail {
    ticket: Ticket,
    branches: Vec<String>,
    label: String,
    effects: Vec<&'static str>,
    session: SessionState,
}

#[tauri::command]
pub fn boot(app: State<Cockpit>) -> Boot {
    Boot { missing: app.missing.clone(), config_error: app.config_error.clone() }
}

#[tauri::command(async)]
pub fn list_tickets(app: State<Cockpit>) -> Answer<Vec<Section>> {
    tickets::list_board(&app.runner).map(tickets::sections)
}

/// Tickets with a session in tmux, and whether Claude crashed there.
#[tauri::command(async)]
pub fn live_sessions(app: State<Cockpit>) -> Answer<Vec<(u32, bool)>> {
    sessions::live(&app.runner, &app.tmux_conf)
}

#[tauri::command(async)]
pub fn ticket_detail(app: State<Cockpit>, number: u32) -> Answer<Detail> {
    let ticket = tickets::get(&app.runner, number)?;
    let branches = match env::branches(&app.runner) {
        Ok(all) => ticket.own_branches(&all),
        // The container is off: what GitHub knows is enough until the ticket starts.
        Err(_) => ticket.linked.iter().cloned().chain(ticket.prs.iter().map(|p| p.branch.clone())).collect(),
    };
    let effects = start::effects(&ticket, !branches.is_empty());
    let session = sessions::state(&app.runner, &app.store, &app.tmux_conf, &app.home, number)?;
    Ok(Detail { ticket, branches, label: start::label(&effects), effects, session })
}

#[tauri::command(async)]
pub fn env_status(app: State<Cockpit>) -> EnvStatus {
    env::status(&app.runner)
}

#[tauri::command(async)]
pub fn start_ticket(app: State<Cockpit>, request: StartRequest, on_step: Channel<StepEvent>) -> Answer<StartOutcome> {
    let _busy = app.starting.try_lock().map_err(|_| CmdError::new("start", "Another ticket is being prepared"))?;
    let launch = app.launch()?;
    start::start(&app.runner, &app.store, &app.config, &launch, &request, &mut |event| {
        let _ = on_step.send(event);
    })
}

#[tauri::command(async)]
pub fn status_options(app: State<Cockpit>) -> Answer<Vec<String>> {
    tickets::status_names(&app.runner)
}

#[tauri::command(async)]
pub fn change_status(app: State<Cockpit>, number: u32, expected: Option<String>, target: String) -> Answer<StatusChange> {
    tickets::set_status(&app.runner, number, expected.as_deref(), &target)
}

/// Resumes the known conversation, or starts a new one (`fresh`), without touching the branch.
#[tauri::command(async)]
pub fn open_session(app: State<Cockpit>, number: u32, fresh: bool) -> Answer<()> {
    // Without a conversation to resume, the session starts with the prompt.
    let known = !fresh && sessions::conversation(&app.store, &app.home, number).is_some();
    let prompt = if known { String::new() } else { sessions::prompt_for(&app.config, &tickets::get(&app.runner, number)?) };
    sessions::open(&app.runner, &app.store, &app.launch()?, number, &prompt, fresh)
}

#[tauri::command(async)]
pub fn term_attach(
    app: State<Cockpit>,
    number: u32,
    cols: u16,
    rows: u16,
    on_data: Channel<InvokeResponseBody>,
    on_exit: Channel<()>,
) -> Answer<u32> {
    let program = app.runner.program(Tool::Tmux).ok_or_else(|| CmdError::new("tmux", "not installed"))?;
    let args = sessions::attach_args(&app.tmux_conf, number);
    let spec = Spec { program, args: &args, env: app.runner.env(), cols, rows };
    app.terms
        .open(
            spec,
            Box::new(move |bytes| {
                let _ = on_data.send(InvokeResponseBody::Raw(bytes));
            }),
            Box::new(move || {
                let _ = on_exit.send(());
            }),
        )
        .map_err(|e| CmdError::new("terminal", e))
}

// The next three are not async: they run in the order the keys were pressed.
#[tauri::command]
pub fn term_write(app: State<Cockpit>, id: u32, data: String) -> Result<(), String> {
    app.terms.write(id, &data)
}

#[tauri::command]
pub fn term_resize(app: State<Cockpit>, id: u32, cols: u16, rows: u16) -> Result<(), String> {
    app.terms.resize(id, cols, rows)
}

#[tauri::command]
pub fn term_close(app: State<Cockpit>, id: u32) {
    app.terms.close(id)
}

/// Text selected in the terminal: tmux hands it over, the page cannot always reach the clipboard itself.
#[tauri::command(async)]
pub fn copy_text(text: String) -> Result<(), String> {
    let mut child =
        Command::new("/usr/bin/pbcopy").env("LANG", "en_US.UTF-8").stdin(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    child.stdin.take().expect("piped").write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    child.wait().map(drop).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn open_link(app: State<Cockpit>, kind: String, number: u32) -> Answer<()> {
    let url = match kind.as_str() {
        "ticket" => format!("https://github.com/{REPO}/issues/{number}"),
        "pr" => format!("https://github.com/{REPO}/pull/{number}"),
        "app" => env::APP_URL.to_string(),
        _ => return Err(CmdError::new("open", format!("Unknown link: {kind}"))),
    };
    run_ok(&app.runner, Tool::Open, &[&url]).map(drop)
}
