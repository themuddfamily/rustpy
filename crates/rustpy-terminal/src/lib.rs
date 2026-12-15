//! RustPy IDE — embedded terminal: PTY-backed shell with VT100/xterm
//! emulation (roadmap §6 "Terminal").

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use portable_pty::{MasterPty, PtySize};

pub use vt100;
pub mod bell;
pub mod integration;
pub mod session;

/// A key press translated to terminal input bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Encodes a key press as the byte sequence an xterm would send.
pub fn key_to_bytes(key: Key, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if mods.alt
        && matches!(
            key,
            Key::Char(_) | Key::Enter | Key::Backspace | Key::Tab | Key::Escape
        )
    {
        out.push(0x1b);
    }
    let arrow = |letter: u8, out: &mut Vec<u8>| {
        if mods.ctrl || mods.shift || mods.alt {
            let m = 1 + (mods.shift as u8) + (mods.alt as u8) * 2 + (mods.ctrl as u8) * 4;
            out.extend_from_slice(format!("\x1b[1;{m}{}", letter as char).as_bytes());
        } else if app_cursor {
            out.extend_from_slice(&[0x1b, b'O', letter]);
        } else {
            out.extend_from_slice(&[0x1b, b'[', letter]);
        }
    };
    match key {
        Key::Char(c) => {
            if mods.ctrl {
                let lower = c.to_ascii_lowercase();
                if lower.is_ascii_lowercase() {
                    out.push(lower as u8 - b'a' + 1);
                } else {
                    match c {
                        '[' | '3' => out.push(0x1b),
                        '\\' | '4' => out.push(0x1c),
                        ']' | '5' => out.push(0x1d),
                        '^' | '6' => out.push(0x1e),
                        '_' | '7' | '/' => out.push(0x1f),
                        ' ' | '2' | '@' => out.push(0),
                        _ => return None,
                    }
                }
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        Key::Enter => out.push(b'\r'),
        Key::Backspace => out.push(if mods.ctrl { 0x08 } else { 0x7f }),
        Key::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        Key::Escape => out.push(0x1b),
        Key::Up => arrow(b'A', &mut out),
        Key::Down => arrow(b'B', &mut out),
        Key::Right => arrow(b'C', &mut out),
        Key::Left => arrow(b'D', &mut out),
        Key::Home => arrow(b'H', &mut out),
        Key::End => arrow(b'F', &mut out),
        Key::PageUp | Key::PageDown | Key::Delete | Key::Insert => {
            let code = match key {
                Key::PageUp => 5,
                Key::PageDown => 6,
                Key::Delete => 3,
                _ => 2,
            };
            let modifier =
                1 + u8::from(mods.shift) + u8::from(mods.alt) * 2 + u8::from(mods.ctrl) * 4;
            out.extend_from_slice(
                if modifier > 1 {
                    format!("\x1b[{code};{modifier}~")
                } else {
                    format!("\x1b[{code}~")
                }
                .as_bytes(),
            );
        }
        Key::F(n) => {
            if mods.ctrl || mods.alt || mods.shift {
                let modifier =
                    1 + u8::from(mods.shift) + u8::from(mods.alt) * 2 + u8::from(mods.ctrl) * 4;
                let sequence = match n {
                    1..=4 => format!("\x1b[1;{modifier}{}", (b'P' + n - 1) as char),
                    5..=12 => {
                        let code = [15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)];
                        format!("\x1b[{code};{modifier}~")
                    }
                    _ => return None,
                };
                out.extend_from_slice(sequence.as_bytes());
                return Some(out);
            }
            let seq: &[u8] = match n {
                1 => b"\x1bOP",
                2 => b"\x1bOQ",
                3 => b"\x1bOR",
                4 => b"\x1bOS",
                5 => b"\x1b[15~",
                6 => b"\x1b[17~",
                7 => b"\x1b[18~",
                8 => b"\x1b[19~",
                9 => b"\x1b[20~",
                10 => b"\x1b[21~",
                11 => b"\x1b[23~",
                12 => b"\x1b[24~",
                _ => return None,
            };
            out.extend_from_slice(seq);
        }
    }
    Some(out)
}

/// Rows of scrollback kept above the live screen.
pub const SCROLLBACK_LINES: usize = 10_000;

/// A cell position in the whole terminal buffer: `line` counts rows from the
/// oldest scrollback row (0) down through the live screen, so it does not
/// change when the view is scrolled; `col` is a cell column (a caret position
/// in `0..=cols` when used as a range bound).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferPos {
    pub line: usize,
    pub col: u16,
}

impl BufferPos {
    pub const fn new(line: usize, col: u16) -> Self {
        Self { line, col }
    }
}

/// Number of rows currently held in the scrollback above the live screen
/// (always 0 on the alternate screen). The view's scroll offset is kept.
pub fn history_len(screen: &mut vt100::Screen) -> usize {
    let offset = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let len = screen.scrollback();
    screen.set_scrollback(offset);
    len
}

/// Plain text between two buffer positions (`end` exclusive), e.g. a mouse
/// selection that may reach into the scrollback. Rows the terminal wrapped
/// are joined without a newline; trailing blanks are dropped where a
/// selected row runs to its end. The view's scroll offset is restored.
pub fn buffer_text(screen: &mut vt100::Screen, start: BufferPos, end: BufferPos) -> String {
    let mut out = String::new();
    if end <= start {
        return out;
    }
    let saved = screen.scrollback();
    let hist = history_len(screen);
    let (rows, cols) = screen.size();
    let total = hist + usize::from(rows);
    let mut offset = saved;
    let last = end.line.min(total.saturating_sub(1));
    for line in start.line..=last {
        // Scroll just enough that `line` is on screen, then read it as a visible row.
        let top = hist - offset;
        if line < top || line >= top + usize::from(rows) {
            offset = hist.saturating_sub(line);
            screen.set_scrollback(offset);
        }
        let row = (line - (hist - offset)) as u16;
        let c0 = if line == start.line {
            start.col.min(cols)
        } else {
            0
        };
        let c1 = if line == end.line {
            end.col.min(cols)
        } else {
            cols
        };
        let wrapped = screen.row_wrapped(row);
        let text = screen.contents_between(row, c0, row, c1);
        if line == last {
            out.push_str(if c1 >= cols && !wrapped {
                text.trim_end()
            } else {
                &text
            });
        } else if wrapped {
            out.push_str(&text);
        } else {
            out.push_str(text.trim_end());
            out.push('\n');
        }
    }
    screen.set_scrollback(saved);
    out
}

/// Terminal queries that programs send and then wait for an answer to (as
/// PowerShell's line editor does for the cursor position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Query {
    /// DSR 6: cursor position report.
    CursorPosition,
    /// DSR 5: device status.
    Status,
    /// Primary device attributes.
    Attributes,
}

const QUERIES: &[(&[u8], Query)] = &[
    (b"\x1b[6n", Query::CursorPosition),
    (b"\x1b[5n", Query::Status),
    (b"\x1b[c", Query::Attributes),
    (b"\x1b[0c", Query::Attributes),
];

impl Query {
    fn reply(self, screen: &vt100::Screen) -> String {
        match self {
            Query::CursorPosition => {
                let (row, col) = screen.cursor_position();
                format!("\x1b[{};{}R", row + 1, col + 1)
            }
            Query::Status => "\x1b[0n".into(),
            // A VT100 with advanced video, as xterm-compatible terminals report.
            Query::Attributes => "\x1b[?1;2c".into(),
        }
    }
}

/// Splits program output into segments, each ending with the query (if any)
/// that the terminal must answer once that segment is shown. A possible query
/// cut off at the end of `data` is kept in `held` for the next read.
fn split_queries(held: &mut Vec<u8>, data: &[u8]) -> Vec<(Vec<u8>, Option<Query>)> {
    let mut all = std::mem::take(held);
    all.extend_from_slice(data);
    let mut out = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < all.len() {
        if all[i] != 0x1b {
            i += 1;
            continue;
        }
        let rest = &all[i..];
        if let Some((text, query)) = QUERIES.iter().find(|(text, _)| rest.starts_with(text)) {
            i += text.len();
            out.push((all[start..i].to_vec(), Some(*query)));
            start = i;
        } else if QUERIES
            .iter()
            .any(|(text, _)| rest.len() < text.len() && text.starts_with(rest))
        {
            *held = rest.to_vec();
            all.truncate(i);
            break;
        } else {
            i += 1;
        }
    }
    if start < all.len() {
        out.push((all[start..].to_vec(), None));
    }
    out
}

/// The default interactive shell for this platform.
pub fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if Path::new("/bin/bash").exists() {
                    "/bin/bash".into()
                } else {
                    "/bin/sh".into()
                }
            })
    }
}

struct Retirement {
    stop: AtomicBool,
    complete: AtomicBool,
    stamp: Mutex<String>,
}
struct RetainedWaiter {
    state: Arc<Retirement>,
    thread: std::thread::JoinHandle<()>,
}
static RETIRING: Mutex<Vec<RetainedWaiter>> = Mutex::new(Vec::new());

/// Holds a terminal's reader after its PTY reached end of output, before it
/// reports the output drained (see [`Terminal::hold_reader_drain`]).
#[derive(Default)]
struct DrainGate {
    holds: Mutex<usize>,
    released: parking_lot::Condvar,
}
impl DrainGate {
    fn wait_released(&self) {
        let mut holds = self.holds.lock();
        while *holds > 0 {
            self.released.wait(&mut holds);
        }
    }
}

/// Keeps a terminal's reader thread alive, as a reader still consuming output
/// would be, until dropped. For tests of retirement: unlike a second
/// descriptor of the PTY's terminal device, which macOS revokes when the
/// session leader exits, it holds the reader on every platform.
#[doc(hidden)]
pub struct ReaderDrainHold(Arc<DrainGate>);
impl Drop for ReaderDrainHold {
    fn drop(&mut self) {
        *self.0.holds.lock() -= 1;
        self.0.released.notify_all();
    }
}

/// Poll dropped terminal owners, including hidden tabs. Never joins a live worker.
pub fn poll_retiring_terminals() -> Vec<String> {
    let mut owners = RETIRING.lock();
    let mut pending = Vec::new();
    let mut index = 0;
    while index < owners.len() {
        if owners[index].state.complete.load(Ordering::Acquire)
            && owners[index].thread.is_finished()
        {
            let _ = owners.swap_remove(index).thread.join();
        } else {
            pending.push(format!(
                "{}:stop-requested={}:complete={}",
                owners[index].state.stamp.lock(),
                owners[index].state.stop.load(Ordering::Acquire),
                owners[index].state.complete.load(Ordering::Acquire)
            ));
            index += 1;
        }
    }
    pending
}

thread_local! {
    /// PTYs spawned on this thread (see [`pty_spawns_on_this_thread`]).
    static PTY_SPAWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many PTYs (processes) were spawned on the calling thread: a user
/// interface checks with it that opening a terminal started none there.
#[doc(hidden)]
pub fn pty_spawns_on_this_thread() -> usize {
    PTY_SPAWNS.with(std::cell::Cell::get)
}

/// What a terminal started by [`Terminal::start`] runs, prepared on its worker.
#[derive(Clone, Debug, Default)]
pub struct StartPlan {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
    /// Bytes sent to the program first, before anything typed while it started.
    pub input: Vec<u8>,
}

/// Whether a terminal's program runs yet (see [`Terminal::start`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartState {
    /// Its start runs on a worker; input is queued until it runs.
    Starting,
    Running,
    /// It could not be started (or the start was cancelled).
    Failed(String),
}

/// The connection to the program: none while it starts (input is queued),
/// its PTY while it runs.
enum Link {
    Starting {
        queued: Vec<u8>,
        size: (u16, u16),
    },
    Running {
        writer: Arc<Mutex<Box<dyn Write + Send>>>,
        master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
        pid: Option<u32>,
    },
    Failed(String),
}

/// The state a terminal shares with its worker, reader and waiter threads.
#[derive(Clone)]
struct Shared {
    retirement: Arc<Retirement>,
    tracker: Arc<Mutex<integration::Tracker>>,
    drain_gate: Arc<DrainGate>,
    parser: Arc<Mutex<vt100::Parser>>,
    link: Arc<Mutex<Link>>,
    exited: Arc<AtomicBool>,
    generation: Arc<Generation>,
}

/// A started program: what its waiter supervises until it retired.
struct Connected {
    owner: rustpy_run::pty_owner::PtyOwner,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    reader: std::thread::JoinHandle<()>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
}

impl Shared {
    fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        Self {
            retirement: Arc::new(Retirement {
                stop: AtomicBool::new(false),
                complete: AtomicBool::new(false),
                stamp: Mutex::new("starting".into()),
            }),
            tracker: Arc::new(Mutex::new(integration::Tracker::default())),
            drain_gate: Arc::new(DrainGate::default()),
            parser: Arc::new(Mutex::new(vt100::Parser::new(rows, cols, scrollback))),
            link: Arc::new(Mutex::new(Link::Starting {
                queued: Vec::new(),
                size: (cols, rows),
            })),
            exited: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(Generation::default()),
        }
    }

    /// The start failed or was cancelled: nothing runs, the terminal is finished.
    fn fail(&self, message: String) {
        *self.link.lock() = Link::Failed(message);
        self.exited.store(true, Ordering::Release);
        self.retirement.complete.store(true, Ordering::Release);
        self.generation.bump();
    }

    /// Spawns the program on a PTY of the terminal's current size and its
    /// reader thread, then sends it `plan.input` and the queued input in order.
    fn connect(&self, plan: &StartPlan) -> anyhow::Result<Connected> {
        let (cols, rows) = match &*self.link.lock() {
            Link::Starting { size, .. } => *size,
            _ => anyhow::bail!("the terminal is not starting"),
        };
        PTY_SPAWNS.with(|n| n.set(n.get() + 1));
        let parts = rustpy_run::pty_owner::OwnedPty::spawn(
            &plan.program,
            &plan.args,
            &plan.cwd,
            &plan.env,
            PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            },
        )?;
        let owner = parts.owner;
        let child = parts.child;
        let pid = child.process_id();
        let mut reader = parts.reader;
        let writer = Arc::new(Mutex::new(parts.writer));
        let master = Arc::new(Mutex::new(parts.master));
        *self.retirement.stamp.lock() = owner.stamp();
        let reader_thread = {
            let drain_gate = self.drain_gate.clone();
            let parser = self.parser.clone();
            let tracker = self.tracker.clone();
            let exited = self.exited.clone();
            let generation = self.generation.clone();
            let replies = writer.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let mut held = Vec::new();
                let output = |bytes: &[u8]| {
                    tracker.lock().process(bytes);
                    parser.lock().process(bytes);
                };
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::BrokenPipe
                                // Unix PTY masters report EIO after the last slave closes.
                                || cfg!(unix) && error.raw_os_error() == Some(5) =>
                        {
                            break
                        }
                        Err(_) => return,
                        Ok(n) => {
                            for (bytes, query) in split_queries(&mut held, &buf[..n]) {
                                output(&bytes);
                                if let Some(query) = query {
                                    // Answer after the preceding output, as a terminal would.
                                    let reply = query.reply(parser.lock().screen());
                                    let mut writer = replies.lock();
                                    let _ = writer.write_all(reply.as_bytes());
                                    let _ = writer.flush();
                                }
                            }
                            generation.bump();
                        }
                    }
                }
                drain_gate.wait_released();
                output(&std::mem::take(&mut held));
                exited.store(true, Ordering::Release);
                generation.bump();
            })
        };
        {
            // Under the link's lock, so input typed meanwhile cannot overtake it.
            let mut link = self.link.lock();
            let (queued, size) = match std::mem::replace(
                &mut *link,
                Link::Running {
                    writer: writer.clone(),
                    master: master.clone(),
                    pid,
                },
            ) {
                Link::Starting { queued, size } => (queued, size),
                _ => (Vec::new(), (cols, rows)),
            };
            if size != (cols, rows) {
                let _ = master.lock().resize(PtySize {
                    rows: size.1,
                    cols: size.0,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
            let mut writer = writer.lock();
            for bytes in [&plan.input, &queued] {
                if !bytes.is_empty() {
                    let _ = writer.write_all(bytes);
                }
            }
            let _ = writer.flush();
        }
        self.generation.bump();
        Ok(Connected {
            owner,
            child,
            reader: reader_thread,
            master,
        })
    }

    /// Polls the program until it exited (stopping it once asked to) and its
    /// output was drained.
    fn supervise(&self, connected: Connected) {
        let Connected {
            owner,
            mut child,
            reader,
            master,
        } = connected;
        let state = &self.retirement;
        let mut reaped = false;
        loop {
            if state.stop.load(Ordering::Acquire) {
                owner.request_stop();
            }
            if !reaped {
                match owner.poll(child.as_mut()) {
                    Ok(Some(_)) => reaped = true,
                    Ok(None) => {}
                    Err(_) => owner.request_stop(),
                }
                *state.stamp.lock() = owner.stamp();
            }
            if reaped && reader.is_finished() {
                // Both physical retirement and pipe consumption precede
                // completion. A reader panic cannot falsely acknowledge drain.
                if reader.join().is_err() || !self.exited.load(Ordering::Acquire) {
                    state.stamp.lock().push_str(":reader-drain-error=true");
                    return;
                }
                drop(master);
                state.complete.store(true, Ordering::Release);
                self.generation.bump();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// A terminal session whose PTY retirement is supervised off the UI thread.
pub struct Terminal {
    pub scrollback_limit: usize,
    waiter: Option<std::thread::JoinHandle<()>>,
    retirement: Arc<Retirement>,
    tracker: Arc<Mutex<integration::Tracker>>,
    drain_gate: Arc<DrainGate>,
    pub cwd: std::path::PathBuf,
    parser: Arc<Mutex<vt100::Parser>>,
    link: Arc<Mutex<Link>>,
    exited: Arc<AtomicBool>,
    pub cols: u16,
    pub rows: u16,
    pub shell: String,
    /// Incremented whenever new output arrived (for repaint scheduling).
    generation: Arc<Generation>,
}

/// The output generation of a terminal, and who to wake when it changes.
#[derive(Default)]
struct Generation {
    value: std::sync::atomic::AtomicU64,
    waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Generation {
    fn bump(&self) {
        self.value.fetch_add(1, Ordering::Relaxed);
        if let Some(waker) = self.waker.lock().clone() {
            waker();
        }
    }
}

impl Terminal {
    /// Spawns `shell` (or the default) in a new PTY.
    pub fn spawn(
        shell: Option<&str>,
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<Terminal> {
        let shell = shell.map(str::to_owned).unwrap_or_else(default_shell);
        let args: Vec<String> = if !cfg!(windows)
            && (shell.ends_with("bash") || shell.ends_with("zsh") || shell.ends_with("fish"))
        {
            vec!["-l".into()]
        } else {
            Vec::new()
        };
        Self::spawn_command(&shell, &args, cwd, env, cols, rows)
    }

    /// Spawns an arbitrary program (e.g. `python -i`) in a new PTY.
    pub fn spawn_command(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<Terminal> {
        Self::spawn_configured(program, args, cwd, env, cols, rows, SCROLLBACK_LINES)
    }

    fn with_shared(
        shared: &Shared,
        shell: String,
        cwd: &Path,
        cols: u16,
        rows: u16,
        scrollback: usize,
        waiter: std::thread::JoinHandle<()>,
    ) -> Terminal {
        Terminal {
            scrollback_limit: scrollback,
            waiter: Some(waiter),
            retirement: shared.retirement.clone(),
            tracker: shared.tracker.clone(),
            drain_gate: shared.drain_gate.clone(),
            cwd: cwd.to_path_buf(),
            parser: shared.parser.clone(),
            link: shared.link.clone(),
            exited: shared.exited.clone(),
            cols,
            rows,
            shell,
            generation: shared.generation.clone(),
        }
    }

    /// Spawns `program` on the calling thread (see [`Self::start`] for a
    /// start that does not wait for it).
    pub fn spawn_configured(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
        scrollback: usize,
    ) -> anyhow::Result<Terminal> {
        anyhow::ensure!(cols > 0 && rows > 0, "Terminal dimensions must be positive");
        let scrollback = scrollback.clamp(100, 1_000_000);
        let shared = Shared::new(cols, rows, scrollback);
        let plan = StartPlan {
            program: program.to_string(),
            args: args.to_vec(),
            cwd: cwd.to_path_buf(),
            env: env.to_vec(),
            input: Vec::new(),
        };
        let connected = shared.connect(&plan)?;
        let waiter = {
            let shared = shared.clone();
            std::thread::spawn(move || shared.supervise(connected))
        };
        Ok(Self::with_shared(
            &shared,
            program.to_string(),
            cwd,
            cols,
            rows,
            scrollback,
            waiter,
        ))
    }

    /// Returns at once with a terminal that is starting: `prepare` (e.g.
    /// writing startup files) and the spawn run on a worker, which then
    /// supervises the program as [`Self::spawn_configured`]'s waiter does.
    /// Input written meanwhile is queued and sent, in order, after
    /// `StartPlan::input`; a terminal killed or dropped before its program
    /// was spawned spawns none. A failed start ends the terminal with
    /// [`StartState::Failed`]. `shell` names the program until it runs.
    pub fn start(
        shell: &str,
        cwd: &Path,
        cols: u16,
        rows: u16,
        scrollback: usize,
        prepare: impl FnOnce() -> anyhow::Result<StartPlan> + Send + 'static,
    ) -> Terminal {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let scrollback = scrollback.clamp(100, 1_000_000);
        let shared = Shared::new(cols, rows, scrollback);
        let waiter = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("terminal start".into())
                .spawn(move || {
                    let cancelled = || shared.retirement.stop.load(Ordering::Acquire);
                    let plan = match prepare() {
                        Ok(plan) => plan,
                        Err(error) => return shared.fail(error.to_string()),
                    };
                    if cancelled() {
                        *shared.retirement.stamp.lock() = "cancelled".into();
                        return shared.fail("cancelled".into());
                    }
                    match shared.connect(&plan) {
                        Ok(connected) => shared.supervise(connected),
                        Err(error) => shared.fail(error.to_string()),
                    }
                })
                .expect("terminal start thread")
        };
        Self::with_shared(
            &shared,
            shell.to_string(),
            cwd,
            cols,
            rows,
            scrollback,
            waiter,
        )
    }

    /// Whether the program runs yet, or why it could not be started.
    pub fn start_state(&self) -> StartState {
        match &*self.link.lock() {
            Link::Starting { .. } => StartState::Starting,
            Link::Running { .. } => StartState::Running,
            Link::Failed(message) => StartState::Failed(message.clone()),
        }
    }

    /// Whether the program is still being started (see [`Self::start`]).
    pub fn is_starting(&self) -> bool {
        matches!(&*self.link.lock(), Link::Starting { .. })
    }

    pub fn generation(&self) -> u64 {
        self.generation.value.load(Ordering::Relaxed)
    }

    /// Calls `waker` (from the terminal's threads) whenever the generation
    /// changes: new output, or the process ended. A user interface repaints
    /// from it instead of polling while the terminal is quiet.
    pub fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *self.generation.waker.lock() = Some(waker);
    }

    pub fn metadata(&self) -> integration::Metadata {
        self.tracker.lock().metadata.clone()
    }
    pub fn note_command(&self, command: &str) {
        self.tracker.lock().command(command);
    }
    pub fn take_clipboard(&self) -> Option<String> {
        self.tracker.lock().metadata.clipboard.take()
    }
    pub fn current_directory(&self) -> std::path::PathBuf {
        self.tracker
            .lock()
            .metadata
            .cwd
            .clone()
            .unwrap_or_else(|| self.cwd.clone())
    }
    pub fn clear(&self) {
        clear_buffer(&mut self.parser.lock(), self.scrollback_limit);
        self.generation.bump();
    }
    pub fn all_text(&self) -> String {
        let mut parser = self.parser.lock();
        let screen = parser.screen_mut();
        let history = history_len(screen);
        let (rows, cols) = screen.size();
        buffer_text(
            screen,
            BufferPos::new(0, 0),
            BufferPos::new(history + usize::from(rows) - 1, cols),
        )
    }
    pub fn find(&self, query: &str) -> Vec<BufferPos> {
        find_buffer(self.parser.lock().screen_mut(), query)
    }
    pub fn reveal(&self, position: BufferPos) {
        let mut parser = self.parser.lock();
        let screen = parser.screen_mut();
        let hist = history_len(screen);
        screen.set_scrollback(hist.saturating_sub(position.line));
    }
    pub fn process_id(&self) -> Option<u32> {
        match &*self.link.lock() {
            Link::Running { pid, .. } => *pid,
            _ => None,
        }
    }

    /// Sends raw bytes to the shell; while it starts they are queued.
    pub fn write(&mut self, bytes: &[u8]) {
        let writer = match &mut *self.link.lock() {
            Link::Starting { queued, .. } => {
                queued.extend_from_slice(bytes);
                return;
            }
            Link::Running { writer, .. } => writer.clone(),
            Link::Failed(_) => return,
        };
        let mut writer = writer.lock();
        let _ = writer.write_all(bytes);
        let _ = writer.flush();
    }

    pub fn send_key(&mut self, key: Key, mods: Mods) {
        let app_cursor = self.parser.lock().screen().application_cursor();
        if let Some(bytes) = key_to_bytes(key, mods, app_cursor) {
            self.write(&bytes);
        }
    }
    pub fn mouse(&mut self, button: u8, col: u16, row: u16, pressed: bool, motion: bool) {
        let encoding = self.with_screen(|s| s.mouse_protocol_encoding());
        let code = button + if motion { 32 } else { 0 };
        if encoding == vt100::MouseProtocolEncoding::Sgr {
            self.write(
                format!(
                    "\x1b[<{code};{col};{row}{}",
                    if pressed { 'M' } else { 'm' }
                )
                .as_bytes(),
            );
        } else {
            let code = if pressed { code } else { 3 };
            if encoding == vt100::MouseProtocolEncoding::Utf8 {
                let text = [
                    char::from(code + 32),
                    char::from_u32(u32::from(col) + 32).unwrap_or(' '),
                    char::from_u32(u32::from(row) + 32).unwrap_or(' '),
                ]
                .into_iter()
                .collect::<String>();
                self.write(b"\x1b[M");
                self.write(text.as_bytes());
            } else if col <= 223 && row <= 223 {
                self.write(&[27, b'[', b'M', code + 32, col as u8 + 32, row as u8 + 32]);
            }
        }
    }

    /// Whether the running application enabled bracketed paste (multi-line
    /// pastes are then not executed line by line).
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.parser.lock().screen().bracketed_paste()
    }

    /// Pastes text (bracketed paste when the application asked for it).
    pub fn paste(&mut self, text: &str) {
        let bracketed = self.parser.lock().screen().bracketed_paste();
        if bracketed {
            self.write(b"\x1b[200~");
            self.write(text.as_bytes());
            self.write(b"\x1b[201~");
        } else {
            self.write(text.replace('\n', "\r").as_bytes());
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if cols == self.cols && rows == self.rows || cols == 0 || rows == 0 {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.parser.lock().screen_mut().set_size(rows, cols);
        let master = match &mut *self.link.lock() {
            Link::Starting { size, .. } => {
                // The worker sizes the PTY once it exists.
                *size = (cols, rows);
                return;
            }
            Link::Running { master, .. } => master.clone(),
            Link::Failed(_) => return,
        };
        let _ = master.lock().resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Runs `f` with the current screen.
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let p = self.parser.lock();
        f(p.screen())
    }

    /// Runs `f` with the current screen and the number of scrollback rows
    /// above it, read consistently under one lock (see [`BufferPos`]).
    pub fn with_buffer<R>(&self, f: impl FnOnce(&vt100::Screen, usize) -> R) -> R {
        let mut p = self.parser.lock();
        let hist = history_len(p.screen_mut());
        f(p.screen(), hist)
    }

    /// Plain text between two buffer positions (see [`buffer_text`]).
    pub fn text_between(&self, start: BufferPos, end: BufferPos) -> String {
        buffer_text(self.parser.lock().screen_mut(), start, end)
    }

    /// Scrolls the viewport into the scrollback (`delta` lines, positive = older).
    pub fn scroll(&self, delta: i32) {
        let mut p = self.parser.lock();
        let cur = p.screen().scrollback() as i32;
        let next = (cur + delta).max(0) as usize;
        p.screen_mut().set_scrollback(next);
    }

    pub fn scroll_to_bottom(&self) {
        self.parser.lock().screen_mut().set_scrollback(0);
    }

    /// Whether the program on the PTY reads its input raw (non-canonical), as
    /// line editors (readline, zle, fish, PSReadLine) do while they wait for a
    /// command. Input typed before that is handled by the kernel's cooked mode
    /// instead: echoed, and with Enter turned into a line feed. `None` where
    /// the PTY has no terminal attributes (Windows ConPTY), and while the
    /// program is not running.
    pub fn reads_raw_input(&self) -> Option<bool> {
        #[cfg(unix)]
        {
            let master = match &*self.link.lock() {
                Link::Running { master, .. } => master.clone(),
                _ => return None,
            };
            let fd = master.lock().as_raw_fd()?;
            // SAFETY: tcgetattr only writes the termios it is given.
            let mut attributes: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut attributes) } != 0 {
                return None;
            }
            Some(attributes.c_lflag & libc::ICANON == 0)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Test support: until the returned hold is dropped, the reader thread
    /// stays alive after the PTY's output ends, so the terminal (and a
    /// dropped one in [`poll_retiring_terminals`]) cannot finish retiring.
    #[doc(hidden)]
    pub fn hold_reader_drain(&self) -> ReaderDrainHold {
        *self.drain_gate.holds.lock() += 1;
        ReaderDrainHold(self.drain_gate.clone())
    }

    pub fn is_alive(&self) -> bool {
        !self.retirement.complete.load(Ordering::Acquire)
    }

    pub fn kill(&mut self) {
        self.retirement.stop.store(true, Ordering::Release);
    }
    pub fn lifecycle_stamp(&self) -> String {
        format!(
            "{}:reader-drained={}:stop-requested={}:complete={}",
            self.retirement.stamp.lock(),
            self.exited.load(Ordering::Acquire),
            self.retirement.stop.load(Ordering::Acquire),
            self.retirement.complete.load(Ordering::Acquire)
        )
    }

    /// Title for the tab: the shell's base name (OSC titles are not tracked by vt100).
    pub fn title(&self) -> String {
        let title = self.tracker.lock().metadata.title.clone();
        if !title.is_empty() {
            return title;
        }
        Path::new(&self.shell)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.shell.clone())
    }

    /// Plain-text contents of the visible screen (for tests / copy).
    pub fn contents(&self) -> String {
        self.parser.lock().screen().contents()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.kill();
        if let Some(thread) = self.waiter.take() {
            RETIRING.lock().push(RetainedWaiter {
                state: self.retirement.clone(),
                thread,
            });
        }
    }
}

pub fn clear_buffer(parser: &mut vt100::Parser, scrollback: usize) {
    let screen = parser.screen();
    let (rows, cols) = screen.size();
    let modes = screen.input_mode_formatted();
    let attrs = screen.attributes_formatted();
    let alternate = screen.alternate_screen();
    *parser = vt100::Parser::new(rows, cols, scrollback);
    if alternate {
        parser.process(b"\x1b[?1049h");
    }
    parser.process(&modes);
    parser.process(&attrs);
}

pub fn find_buffer(screen: &mut vt100::Screen, query: &str) -> Vec<BufferPos> {
    if query.is_empty() {
        return Vec::new();
    }
    let saved = screen.scrollback();
    let history = history_len(screen);
    let (rows, cols) = screen.size();
    let mut text = String::new();
    let mut starts = Vec::new();
    for line in 0..history + usize::from(rows) {
        screen.set_scrollback(history.saturating_sub(line));
        let row = (line - (history - screen.scrollback())) as u16;
        starts.push((text.len(), line));
        let contents = screen.contents_between(row, 0, row, cols);
        text.push_str(if screen.row_wrapped(row) {
            &contents
        } else {
            contents.trim_end()
        });
        if !screen.row_wrapped(row) {
            text.push('\n');
        }
    }
    screen.set_scrollback(saved);
    text.match_indices(query)
        .take(10000)
        .map(|(byte, _)| {
            let index = starts
                .partition_point(|(start, _)| *start <= byte)
                .saturating_sub(1);
            let (start, line) = starts[index];
            BufferPos::new(
                line,
                text[start..byte].chars().count().min(usize::from(u16::MAX)) as u16,
            )
        })
        .collect()
}

#[cfg(test)]
mod workspace_regressions {
    use super::*;
    #[test]
    fn clearing_removes_real_scrollback_and_keeps_bracketed_paste() {
        let mut parser = vt100::Parser::new(2, 20, 100);
        parser.process(b"old\r\nolder\r\nlatest\r\n\x1b[?2004h");
        assert!(history_len(parser.screen_mut()) > 0);
        clear_buffer(&mut parser, 100);
        assert_eq!(history_len(parser.screen_mut()), 0);
        assert!(parser.screen().bracketed_paste());
        assert!(parser.screen().contents().is_empty());
    }
    #[test]
    fn terminal_queries_are_answered_after_the_output_before_them() {
        let mut held = Vec::new();
        let parts = split_queries(&mut held, b"ab\x1b[6ncd\x1b[");
        assert_eq!(
            parts,
            vec![
                (b"ab\x1b[6n".to_vec(), Some(Query::CursorPosition)),
                (b"cd".to_vec(), None)
            ]
        );
        assert_eq!(held, b"\x1b[");
        let parts = split_queries(&mut held, b"5n\x1b[31mx\x1b[c");
        assert_eq!(
            parts,
            vec![
                (b"\x1b[5n".to_vec(), Some(Query::Status)),
                (b"\x1b[31mx\x1b[c".to_vec(), Some(Query::Attributes))
            ]
        );
        assert!(held.is_empty());
        let mut parser = vt100::Parser::new(5, 20, 0);
        parser.process(b"one\r\ntwo");
        assert_eq!(Query::CursorPosition.reply(parser.screen()), "\x1b[2;4R");
    }

    /// A shell that starts a background descendant, prints `CHILD:` and then
    /// waits: `/bin/sh` on Unix, an interactive `cmd.exe` under ConPTY on Windows.
    fn waiting_shell() -> Terminal {
        #[cfg(unix)]
        {
            Terminal::spawn_command(
                "/bin/sh",
                &[
                    "-c".into(),
                    "sleep 30 & printf 'CHILD:%s\\n' \"$!\"; wait".into(),
                ],
                Path::new("/"),
                &[],
                40,
                5,
            )
            .unwrap()
        }
        #[cfg(windows)]
        {
            let mut terminal = Terminal::spawn_command(
                "cmd.exe",
                &[],
                &std::env::temp_dir(),
                &[("RUSTPY_TERMINAL_MARK".into(), "ready".into())],
                80,
                5,
            )
            .unwrap();
            terminal.write(b"start /B ping -n 30 127.0.0.1 >NUL\r");
            terminal.write(b"echo CHILD:%RUSTPY_TERMINAL_MARK%\r");
            terminal
        }
    }

    #[test]
    fn stopping_owned_terminal_reaps_leader_and_drains_reader() {
        let mut terminal = waiting_shell();
        // The Windows shell echoes its typed command; only the output expands the mark.
        let needle = if cfg!(windows) {
            "CHILD:ready"
        } else {
            "CHILD:"
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !terminal.contents().contains(needle) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            terminal.contents().contains(needle),
            "screen: {}",
            terminal.contents()
        );
        let before = std::time::Instant::now();
        terminal.kill();
        assert!(before.elapsed() < std::time::Duration::from_secs(1));
        while terminal.is_alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let stamp = terminal.lifecycle_stamp();
        assert!(
            !terminal.is_alive(),
            "stopped terminal did not finish: {stamp}"
        );
        assert!(stamp.contains("reaped=true"), "{stamp}");
        assert!(stamp.contains("reader-drained=true"), "{stamp}");
    }

    #[test]
    fn dropping_terminal_retains_waiter_until_pty_retirement() {
        let terminal = waiting_shell();
        let state = terminal.retirement.clone();
        let before = std::time::Instant::now();
        drop(terminal);
        assert!(before.elapsed() < std::time::Duration::from_secs(1));
        assert!(state.stop.load(Ordering::Acquire));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !state.complete.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            poll_retiring_terminals();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            state.complete.load(Ordering::Acquire),
            "dropped terminal did not retire: {}",
            state.stamp.lock()
        );
        assert!(state.stamp.lock().contains("reaped=true"));
        poll_retiring_terminals();
    }

    /// A reader that is still alive after the child is reaped keeps the
    /// terminal, live or dropped, from reporting that it retired.
    #[test]
    fn held_reader_keeps_reaped_terminal_and_dropped_owner_pending() {
        for dropped in [false, true] {
            let mut terminal = waiting_shell();
            let hold = terminal.hold_reader_drain();
            let owner = terminal
                .lifecycle_stamp()
                .split(':')
                .take(3)
                .collect::<Vec<_>>()
                .join(":");
            terminal.kill();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !terminal.lifecycle_stamp().contains("reaped=true")
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let pending = |terminal: &mut Option<Terminal>| match terminal {
                Some(terminal) => terminal.is_alive(),
                None => poll_retiring_terminals()
                    .iter()
                    .any(|stamp| stamp.starts_with(&owner)),
            };
            let stamp = terminal.lifecycle_stamp();
            assert!(stamp.contains("reaped=true"), "{stamp}");
            let mut terminal = Some(terminal);
            if dropped {
                terminal = None;
            }
            // Long enough for the waiter to have polled many times.
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(
                pending(&mut terminal),
                "retired with a live reader: {stamp}"
            );
            if let Some(terminal) = &terminal {
                assert!(terminal.lifecycle_stamp().contains("reader-drained=false"));
            }
            drop(hold);
            while pending(&mut terminal) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!pending(&mut terminal), "released reader did not retire");
            if let Some(terminal) = &terminal {
                assert!(terminal.lifecycle_stamp().contains("reader-drained=true"));
            }
        }
    }

    /// A shell that exits by itself must also finish: on Windows the reader
    /// only reaches EOF once the pseudoconsole is closed after the exit.
    #[test]
    fn exited_shell_finishes_with_its_reader_drained() {
        #[cfg(unix)]
        let terminal = Terminal::spawn_command(
            "/bin/sh",
            &["-c".into(), "echo DONE:ready".into()],
            Path::new("/"),
            &[],
            40,
            5,
        )
        .unwrap();
        #[cfg(windows)]
        let mut terminal = Terminal::spawn_command(
            "cmd.exe",
            &[],
            &std::env::temp_dir(),
            &[("RUSTPY_TERMINAL_MARK".into(), "ready".into())],
            80,
            5,
        )
        .unwrap();
        #[cfg(windows)]
        terminal.write(b"echo DONE:%RUSTPY_TERMINAL_MARK%& exit\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while terminal.is_alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let stamp = terminal.lifecycle_stamp();
        assert!(
            !terminal.is_alive(),
            "exited terminal did not finish: {stamp}"
        );
        assert!(stamp.contains("reader-drained=true"), "{stamp}");
        assert!(
            terminal.contents().contains("DONE:ready"),
            "screen: {}",
            terminal.contents()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_encoding() {
        assert_eq!(
            key_to_bytes(Key::Char('a'), Mods::default(), false),
            Some(b"a".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Char('c'),
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                false
            ),
            Some(vec![3])
        );
        assert_eq!(
            key_to_bytes(Key::Up, Mods::default(), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_to_bytes(Key::Up, Mods::default(), true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Left,
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Char('x'),
                Mods {
                    alt: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1bx".to_vec())
        );
        assert_eq!(
            key_to_bytes(Key::Enter, Mods::default(), false),
            Some(b"\r".to_vec())
        );
    }

    fn parser_with(rows: u16, cols: u16, bytes: &[u8]) -> vt100::Parser {
        let mut p = vt100::Parser::new(rows, cols, 100);
        p.process(bytes);
        p
    }

    #[test]
    fn buffer_text_reaches_into_scrollback() {
        let mut p = parser_with(3, 10, b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let s = p.screen_mut();
        assert_eq!(history_len(s), 2, "`one` and `two` scrolled off");
        let all = buffer_text(s, BufferPos::new(0, 0), BufferPos::new(4, 10));
        assert_eq!(all, "one\ntwo\nthree\nfour\nfive");
        assert_eq!(
            buffer_text(s, BufferPos::new(1, 1), BufferPos::new(2, 3)),
            "wo\nthr"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(3, 1), BufferPos::new(3, 3)),
            "ou"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(3, 3), BufferPos::new(3, 1)),
            "",
            "reversed range"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(4, 0), BufferPos::new(9, 0)),
            "five",
            "clamped to the buffer"
        );
        assert_eq!(s.scrollback(), 0, "view offset restored");
        // The same positions address the same text while the view is scrolled back.
        s.set_scrollback(2);
        assert_eq!(
            buffer_text(s, BufferPos::new(1, 0), BufferPos::new(3, 4)),
            "two\nthree\nfour"
        );
        assert_eq!(s.scrollback(), 2);
        assert_eq!(history_len(s), 2);
        assert_eq!(s.scrollback(), 2);
    }

    #[test]
    fn buffer_text_joins_wrapped_rows_and_trims_line_ends() {
        let mut p = parser_with(4, 5, b"abcdefgh\r\nab   \r\ncd");
        let s = p.screen_mut();
        // "abcdefgh" wraps after 5 columns: one logical line over two rows.
        assert_eq!(
            buffer_text(s, BufferPos::new(0, 0), BufferPos::new(1, 5)),
            "abcdefgh"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(0, 2), BufferPos::new(3, 5)),
            "cdefgh\nab\ncd"
        );
        // A selection that stops inside a row keeps what it covers.
        assert_eq!(
            buffer_text(s, BufferPos::new(2, 0), BufferPos::new(2, 3)),
            "ab "
        );
    }

    #[test]
    fn runs_a_shell_command() {
        if cfg!(windows) || !Path::new("/bin/sh").exists() {
            return;
        }
        let mut t = Terminal::spawn(Some("/bin/sh"), Path::new("/"), &[], 80, 24).expect("spawn");
        t.write(b"echo RUSTPY_OK_$((1+1))\n");
        let start = std::time::Instant::now();
        while !t.contents().contains("RUSTPY_OK_2") && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(
            t.contents().contains("RUSTPY_OK_2"),
            "screen: {}",
            t.contents()
        );
        t.resize(100, 30);
        assert_eq!(t.cols, 100);
        t.write(b"exit\n");
        let start = std::time::Instant::now();
        while t.is_alive() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(!t.is_alive());
    }

    #[test]
    fn output_and_exit_call_the_waker() {
        if cfg!(windows) || !Path::new("/bin/sh").exists() {
            return;
        }
        let mut t = Terminal::spawn(Some("/bin/sh"), Path::new("/"), &[], 80, 24).expect("spawn");
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = woken.clone();
        t.set_waker(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let before = woken.load(Ordering::SeqCst);
        t.write(b"echo RUSTPY_WAKE\n");
        let start = std::time::Instant::now();
        while woken.load(Ordering::SeqCst) == before && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(woken.load(Ordering::SeqCst) > before, "output wakes");
        t.write(b"exit\n");
        let start = std::time::Instant::now();
        while t.is_alive() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!t.is_alive());
    }
}
#[cfg(test)]
mod modified_key_fixtures {
    use super::*;
    #[test]
    fn alt_arrows_and_modified_function_keys_have_one_control_sequence() {
        assert_eq!(
            key_to_bytes(
                Key::Up,
                Mods {
                    alt: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1b[1;3A".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::F(5),
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1b[15;5~".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::PageDown,
                Mods {
                    shift: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1b[6;2~".to_vec())
        );
    }
}
#[cfg(test)]
mod search_regressions {
    use super::*;
    #[test]
    fn wrapped_search_keeps_physical_rows_and_scroll_position() {
        let mut parser = vt100::Parser::new(3, 5, 100);
        parser.process(b"12345abcdeXYZ\r\nlast\r\n");
        parser.screen_mut().set_scrollback(1);
        let saved = parser.screen().scrollback();
        let results = find_buffer(parser.screen_mut(), "deXYZ");
        assert_eq!(results, vec![BufferPos::new(1, 3)]);
        assert_eq!(parser.screen().scrollback(), saved);
    }
}
#[cfg(all(test, unix))]
mod start_off_the_calling_thread {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A start whose preparation waits until the returned sender is used.
    fn gated(
        plan: StartPlan,
    ) -> (
        Terminal,
        std::sync::mpsc::Sender<()>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let prepared = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = prepared.clone();
        let terminal = Terminal::start("sh", Path::new("/"), 80, 10, 1000, move || {
            let _ = gate.recv();
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(plan)
        });
        (terminal, release, prepared)
    }

    fn reading_shell(input: &[u8]) -> StartPlan {
        StartPlan {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "read a; read b; read c; echo \"GOT:$a|$b|$c\"; sleep 5".into(),
            ],
            cwd: "/".into(),
            env: Vec::new(),
            input: input.to_vec(),
        }
    }

    /// Opening returns before anything is spawned on the calling thread; input
    /// typed while the program starts reaches it after the startup input, in
    /// the order it was typed, and the waker hears that the program runs.
    #[test]
    fn input_typed_while_starting_is_delivered_in_order() {
        let spawned = pty_spawns_on_this_thread();
        let (mut terminal, release, _) = gated(reading_shell(b"first\n"));
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = woken.clone();
        terminal.set_waker(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(terminal.start_state(), StartState::Starting);
        assert!(terminal.is_alive());
        assert_eq!(terminal.process_id(), None);
        terminal.write(b"second\n");
        terminal.resize(60, 12);
        terminal.write(b"third\n");
        release.send(()).unwrap();
        wait("the program", || {
            terminal.contents().contains("GOT:first|second|third")
        });
        assert_eq!(terminal.start_state(), StartState::Running);
        assert!(terminal.process_id().is_some());
        assert!(woken.load(Ordering::SeqCst) > 0, "the start woke the UI");
        assert_eq!(
            pty_spawns_on_this_thread(),
            spawned,
            "nothing was spawned on the calling thread"
        );
        terminal.kill();
        wait("the stopped program", || !terminal.is_alive());
    }

    /// A terminal closed (killed or dropped) while it starts never spawns its
    /// program, and its worker finishes.
    #[test]
    fn closing_a_starting_terminal_starts_no_process() {
        for dropped in [false, true] {
            let marker = std::env::temp_dir().join(format!(
                "rustpy-terminal-cancel-{}-{dropped}",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&marker);
            let (mut terminal, release, prepared) = gated(StartPlan {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), format!("touch '{}'", marker.display())],
                cwd: "/".into(),
                ..Default::default()
            });
            let state = terminal.retirement.clone();
            if dropped {
                drop(terminal);
                release.send(()).unwrap();
                wait("the cancelled start", || {
                    poll_retiring_terminals();
                    state.complete.load(Ordering::Acquire)
                });
            } else {
                terminal.kill();
                release.send(()).unwrap();
                wait("the cancelled start", || !terminal.is_alive());
                assert_eq!(
                    terminal.start_state(),
                    StartState::Failed("cancelled".into())
                );
                assert_eq!(terminal.process_id(), None);
            }
            assert_eq!(prepared.load(Ordering::SeqCst), 1);
            assert_eq!(*state.stamp.lock(), "cancelled", "no process was owned");
            std::thread::sleep(Duration::from_millis(100));
            assert!(!marker.exists(), "the program never ran");
        }
        poll_retiring_terminals();
    }

    /// A program that cannot be started, or a preparation that fails, ends
    /// the terminal with the reason.
    #[test]
    fn a_failed_start_reports_why() {
        let mut terminal = Terminal::start("nothing", Path::new("/"), 80, 10, 1000, || {
            Ok(StartPlan {
                program: "/nonexistent/rustpy-terminal-program".into(),
                cwd: "/".into(),
                ..Default::default()
            })
        });
        terminal.write(b"lost\n");
        wait("the failed start", || !terminal.is_alive());
        assert!(
            matches!(terminal.start_state(), StartState::Failed(message) if !message.is_empty())
        );
        let terminal = Terminal::start("nothing", Path::new("/"), 80, 10, 1000, || {
            anyhow::bail!("no startup files")
        });
        wait("the failed preparation", || !terminal.is_alive());
        assert_eq!(
            terminal.start_state(),
            StartState::Failed("no startup files".into())
        );
    }
}
