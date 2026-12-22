//! Runs the programs the cockpit relies on. Everything goes through `Runner` so tests never touch
//! GitHub, Docker or tmux.
use serde::Serialize;
use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const FALLBACK_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Gh,
    Docker,
    Tmux,
    Claude,
    Curl,
    Open,
}

impl Tool {
    pub const ALL: [Tool; 6] = [Tool::Gh, Tool::Docker, Tool::Tmux, Tool::Claude, Tool::Curl, Tool::Open];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Gh => "gh",
            Tool::Docker => "docker",
            Tool::Tmux => "tmux",
            Tool::Claude => "claude",
            Tool::Curl => "curl",
            Tool::Open => "open",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CmdError {
    pub command: String,
    pub message: String,
}

impl CmdError {
    pub fn new(command: impl Into<String>, message: impl Into<String>) -> Self {
        CmdError { command: command.into(), message: message.into() }
    }
}

impl fmt::Display for CmdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.command, self.message)
    }
}

pub trait Runner: Send + Sync {
    fn run(&self, tool: Tool, args: &[&str], timeout: Duration) -> Result<Output, CmdError>;
}

/// The command as shown in error messages; long arguments (GraphQL, prompts) are cut.
pub fn describe(tool: Tool, args: &[&str]) -> String {
    let full = format!("{} {}", tool.name(), args.join(" "));
    match full.char_indices().nth(120) {
        Some((cut, _)) => format!("{}…", &full[..cut]),
        None => full,
    }
}

pub fn run_ok_for(r: &dyn Runner, tool: Tool, args: &[&str], timeout: Duration) -> Result<String, CmdError> {
    let out = r.run(tool, args, timeout)?;
    if out.code == 0 {
        return Ok(out.stdout);
    }
    let message = [out.stderr.trim(), out.stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("exit code {}", out.code));
    Err(CmdError::new(describe(tool, args), message))
}

pub fn run_ok(r: &dyn Runner, tool: Tool, args: &[&str]) -> Result<String, CmdError> {
    run_ok_for(r, tool, args, DEFAULT_TIMEOUT)
}

fn run_program(program: &Path, args: &[&str], env: &[(String, String)], timeout: Duration) -> Result<Output, String> {
    let start = Instant::now();
    let mut child = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start: {e}"))?;

    // Pipes are drained on their own threads: a full pipe would block the child, and a grandchild that
    // keeps the pipe open must not block us.
    let (done_tx, done) = channel();
    let collect = |mut pipe: Box<dyn Read + Send>| {
        let (buffer, tx) = (Arc::new(Mutex::new(Vec::new())), done_tx.clone());
        let shared = buffer.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 16 * 1024];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                shared.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
            let _ = tx.send(());
        });
        buffer
    };
    let stdout = collect(Box::new(child.stdout.take().expect("piped")));
    let stderr = collect(Box::new(child.stderr.take().expect("piped")));

    let status = match child.wait_timeout(timeout).map_err(|e| e.to_string())? {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer after {} s", start.elapsed().as_secs().max(1)));
        }
    };
    for _ in 0..2 {
        let _ = done.recv_timeout(Duration::from_secs(2));
    }
    let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap()).into_owned();
    Ok(Output { code: status.code().unwrap_or(-1), stdout: text(&stdout), stderr: text(&stderr) })
}

/// The PATH of the user's login shell: an app opened from Finder only gets a minimal one.
pub fn login_path(shell: &Path) -> Option<String> {
    let out = run_program(shell, &["-lic", "printf '%s\\n' \"$PATH\""], &[], Duration::from_secs(5)).ok()?;
    let path = out.stdout.lines().last()?.trim().to_string();
    path.contains('/').then_some(path)
}

pub struct SystemRunner {
    pub path: String,
    programs: HashMap<Tool, PathBuf>,
    env: Vec<(String, String)>,
}

impl SystemRunner {
    pub fn detect() -> (Self, Vec<Tool>) {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        Self::with_path(login_path(Path::new(&shell)).unwrap_or_else(|| FALLBACK_PATH.into()))
    }

    fn with_path(path: String) -> (Self, Vec<Tool>) {
        let find = |name: &str| path.split(':').map(|dir| Path::new(dir).join(name)).find(|p| p.is_file());
        let programs: HashMap<_, _> = Tool::ALL.into_iter().filter_map(|t| Some((t, find(t.name())?))).collect();
        let missing = Tool::ALL.into_iter().filter(|t| !programs.contains_key(t)).collect();
        // Without a UTF-8 locale tmux and Claude garble accents.
        let lang = std::env::var("LANG").ok().filter(|l| l.contains("UTF-8")).unwrap_or_else(|| "en_US.UTF-8".into());
        let env = vec![("PATH".into(), path.clone()), ("LANG".into(), lang)];
        (SystemRunner { path, programs, env }, missing)
    }

    pub fn program(&self, tool: Tool) -> Option<&Path> {
        self.programs.get(&tool).map(PathBuf::as_path)
    }

    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }
}

impl Runner for SystemRunner {
    fn run(&self, tool: Tool, args: &[&str], timeout: Duration) -> Result<Output, CmdError> {
        let program = self.program(tool).ok_or_else(|| CmdError::new(tool.name(), "not installed"))?;
        run_program(program, args, &self.env, timeout).map_err(|m| CmdError::new(describe(tool, args), m))
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;

    type Reply = (i32, String);

    /// Answers by command prefix. Several replies for one prefix are used in order; the last one repeats.
    #[derive(Default)]
    pub struct FakeRunner {
        replies: Mutex<Vec<(String, Vec<Reply>)>>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeRunner {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn on(self, prefix: &str, code: i32, text: &str) -> Self {
            let mut replies = self.replies.lock().unwrap();
            match replies.iter_mut().find(|(p, _)| p == prefix) {
                Some((_, list)) => list.push((code, text.into())),
                None => replies.push((prefix.into(), vec![(code, text.into())])),
            }
            drop(replies);
            self
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        pub fn called(&self, part: &str) -> bool {
            self.calls().iter().any(|c| c.contains(part))
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, tool: Tool, args: &[&str], _timeout: Duration) -> Result<Output, CmdError> {
            let call = format!("{} {}", tool.name(), args.join(" "));
            self.calls.lock().unwrap().push(call.clone());
            let mut replies = self.replies.lock().unwrap();
            // The longest prefix wins, so a test can override a general answer.
            let (_, list) = replies
                .iter_mut()
                .filter(|(p, _)| call.starts_with(p.as_str()))
                .max_by_key(|(p, _)| p.len())
                .unwrap_or_else(|| panic!("unexpected command: {call}"));
            let (code, text) = if list.len() > 1 { list.remove(0) } else { list[0].clone() };
            let (stdout, stderr) = if code == 0 { (text, String::new()) } else { (String::new(), text) };
            Ok(Output { code, stdout, stderr })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeRunner;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A runner whose `curl` is a script written by the test.
    fn scripted(body: &str) -> (tempfile::TempDir, SystemRunner) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("curl");
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        (dir, SystemRunner::with_path(path).0)
    }

    #[test]
    fn run_ok_returns_stderr_on_failure() {
        let r = FakeRunner::new().on("gh api", 1, "HTTP 401: Bad credentials\n");
        let e = run_ok(&r, Tool::Gh, &["api", "user"]).unwrap_err();
        assert_eq!(e.message, "HTTP 401: Bad credentials");
        assert_eq!(e.command, "gh api user");
    }

    #[test]
    fn run_times_out() {
        let (_dir, r) = scripted("sleep 5");
        let start = Instant::now();
        let e = r.run(Tool::Curl, &[], Duration::from_millis(200)).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(e.message.contains("no answer"));
    }

    #[test]
    fn large_output_does_not_block() {
        let (_dir, r) = scripted("head -c 1048576 /dev/zero | tr '\\0' a");
        let out = r.run(Tool::Curl, &[], Duration::from_secs(10)).unwrap();
        assert_eq!((out.code, out.stdout.len()), (0, 1048576));
    }

    #[test]
    fn missing_tools_are_listed() {
        let (runner, missing) = SystemRunner::with_path("/nonexistent".into());
        assert_eq!(missing.len(), Tool::ALL.len());
        assert_eq!(runner.run(Tool::Gh, &[], DEFAULT_TIMEOUT).unwrap_err().message, "not installed");
    }

    #[test]
    fn describe_cuts_long_commands_on_a_character() {
        let text = describe(Tool::Gh, &[&"đ".repeat(500)]);
        assert!(text.ends_with('…') && text.chars().count() == 121);
    }
}
