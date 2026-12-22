//! Pseudo-terminals: one per terminal shown in the window.
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

type OnData = Box<dyn Fn(Vec<u8>) + Send>;
type OnExit = Box<dyn FnOnce() + Send>;

pub struct Spec<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub env: &'a [(String, String)],
    pub cols: u16,
    pub rows: u16,
}

struct Term {
    master: Box<dyn MasterPty + Send>,
    /// Input is queued for a writer thread: it stays in order, and a big paste cannot freeze the window.
    input: Sender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Default)]
pub struct Terms {
    next: AtomicU32,
    open: Arc<Mutex<HashMap<u32, Term>>>,
}

impl Terms {
    /// `on_data` receives raw bytes: a character may be split between two reads.
    pub fn open(&self, spec: Spec, on_data: OnData, on_exit: OnExit) -> Result<u32, String> {
        let size = PtySize { cols: spec.cols.max(2), rows: spec.rows.max(2), pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).map_err(|e| e.to_string())?;
        let mut command = CommandBuilder::new(spec.program);
        command.args(spec.args);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        for (key, value) in spec.env {
            command.env(key, value);
        }
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let mut child = pair.slave.spawn_command(command).map_err(|e| e.to_string())?;
        drop(pair.slave);

        let (input, queue) = channel::<Vec<u8>>();
        let (alive, gone) = channel::<()>();
        std::thread::spawn(move || {
            for bytes in queue {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
            // Dropping the writer types Enter and Ctrl-D: wait until no program is left to receive them.
            let _ = gone.recv();
        });

        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let term = Term { master: pair.master, input, killer: child.clone_killer() };
        self.open.lock().unwrap().insert(id, term);

        let open = self.open.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 32 * 1024];
            while let Ok(n) = reader.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                on_data(chunk[..n].to_vec());
            }
            let _ = child.wait();
            drop(alive);
            open.lock().unwrap().remove(&id);
            on_exit();
        });
        Ok(id)
    }

    pub fn write(&self, id: u32, data: &str) -> Result<(), String> {
        self.with(id, |term| term.input.send(data.as_bytes().to_vec()).map_err(|_| closed()))
    }

    pub fn resize(&self, id: u32, cols: u16, rows: u16) -> Result<(), String> {
        let size = PtySize { cols: cols.max(2), rows: rows.max(2), pixel_width: 0, pixel_height: 0 };
        self.with(id, |term| term.master.resize(size).map_err(|e| e.to_string()))
    }

    /// Ends the program in this terminal. For a tmux client that only detaches; the session lives on.
    pub fn close(&self, id: u32) {
        if let Some(mut term) = self.open.lock().unwrap().remove(&id) {
            let _ = term.killer.kill();
        }
    }

    fn with(&self, id: u32, f: impl FnOnce(&Term) -> Result<(), String>) -> Result<(), String> {
        self.open.lock().unwrap().get(&id).map_or_else(|| Err(closed()), f)
    }
}

fn closed() -> String {
    "This terminal is closed".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::{Duration, Instant};

    fn open(terms: &Terms, command: &str) -> (u32, Receiver<Vec<u8>>, Receiver<()>) {
        let (data_tx, data) = channel();
        let (exit_tx, exit) = channel();
        let mut words = command.split(' ').map(String::from);
        let program = words.next().unwrap();
        let spec = Spec { program: Path::new(&program), args: &words.collect::<Vec<_>>(), env: &[], cols: 80, rows: 24 };
        let on_data = Box::new(move |b| data_tx.send(b).unwrap_or_default());
        let id = terms.open(spec, on_data, Box::new(move || exit_tx.send(()).unwrap_or_default())).expect("terminal opens");
        (id, data, exit)
    }

    fn wait_for(data: &Receiver<Vec<u8>>, needle: &str) -> bool {
        let (end, mut seen) = (Instant::now() + Duration::from_secs(2), Vec::new());
        while Instant::now() < end {
            if let Ok(bytes) = data.recv_timeout(Duration::from_millis(100)) {
                seen.extend(bytes);
            }
            if String::from_utf8_lossy(&seen).contains(needle) {
                return true;
            }
        }
        false
    }

    #[test]
    fn echoes_input() {
        let terms = Terms::default();
        let (id, data, _exit) = open(&terms, "/bin/cat");
        terms.write(id, "xin chào\n").unwrap();
        assert!(wait_for(&data, "xin chào"));
        terms.close(id);
    }

    #[test]
    fn reports_size_after_resize() {
        let terms = Terms::default();
        let (id, data, _exit) = open(&terms, "/bin/sh");
        terms.resize(id, 100, 30).unwrap();
        terms.write(id, "stty size\n").unwrap();
        assert!(wait_for(&data, "30 100"));
        terms.close(id);
    }

    #[test]
    fn exit_calls_on_exit() {
        let terms = Terms::default();
        let (_id, _data, exit) = open(&terms, "/usr/bin/true");
        assert!(exit.recv_timeout(Duration::from_secs(2)).is_ok());
    }

    #[test]
    fn write_after_close_is_error() {
        let terms = Terms::default();
        let (id, _data, _exit) = open(&terms, "/bin/cat");
        terms.close(id);
        assert!(terms.write(id, "x").is_err());
    }

    #[test]
    fn large_paste_does_not_block_the_caller() {
        let terms = Terms::default();
        let (id, _data, _exit) = open(&terms, "/bin/sleep 5");
        let start = Instant::now();
        terms.write(id, &"a".repeat(1_000_000)).ok();
        assert!(start.elapsed() < Duration::from_millis(500));
        terms.close(id);
    }

    /// Dropping the pty writer sends Enter and Ctrl-D: Claude must never receive them.
    #[test]
    fn closing_types_nothing_into_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let (script, got) = (dir.path().join("p.sh"), dir.path().join("got"));
        let body = "trap '' HUP\nstty raw -echo\nexec 3<&0\ncat <&3 > \"$1\" &\necho ready\nsleep 1\nkill $!\n";
        std::fs::write(&script, body).unwrap();
        let terms = Terms::default();
        let (id, data, exit) = open(&terms, &format!("/bin/sh {} {}", script.display(), got.display()));
        assert!(wait_for(&data, "ready"));
        std::thread::sleep(Duration::from_millis(100));
        terms.close(id);
        exit.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"");
    }
}
