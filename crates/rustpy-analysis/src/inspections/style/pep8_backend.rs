//! Full pycodestyle 2.14.0 fallback. Vendored unmodified MIT source from
//! https://github.com/PyCQA/pycodestyle/tree/2.14.0 (license beside source).
//! The isolated interpreter checks syntax text only; no project module executes.
//!
//! One interpreter process per selected interpreter stays running and checks
//! every text it is sent: starting Python and compiling pycodestyle took 100 to
//! 300 ms, which made each re-analysis of a file after an edit that slow. The
//! process ends with the IDE (its input closes), when another interpreter is
//! selected, or after a failure or a timeout (the next check starts a new one).
use super::*;
use std::{
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Mutex,
    },
    time::{Duration, Instant},
};
/// The running checker process, if any.
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
/// Checker processes started in this process (tests assert that checks after
/// the first start none).
static STARTS: AtomicU64 = AtomicU64::new(0);
/// Recent backend results by [`cache_key`], newest last. Re-analysis after
/// a change elsewhere in the project (another file, an index update, an
/// undo) gets the same text and settings and reuses the result.
static RESULTS: Mutex<Vec<(u64, Vec<Problem>)>> = Mutex::new(Vec::new());
const CACHED_RESULTS: usize = 8;
/// Longest reply line read from the checker.
const REPLY_LIMIT: u64 = 2 * 1024 * 1024;
/// How long one check may take before the process is ended.
const DEADLINE: Duration = Duration::from_secs(3);

/// How many checker processes have been started.
#[cfg(test)]
pub(crate) fn processes_started() -> u64 {
    STARTS.load(Ordering::Relaxed)
}

fn cache_key(file: &FileInfo, settings: &StyleInspections, max_length: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    file.text.hash(&mut hasher);
    max_length.hash(&mut hasher);
    settings.pep8_ignore.hash(&mut hasher);
    settings.interpreter.hash(&mut hasher);
    hasher.finish()
}
const CODE: &str = include_str!("../../../resources/pycodestyle/pycodestyle.py");
/// Reads pycodestyle's source (one JSON string line), then one JSON request
/// per line; answers each with `<id> <problems as JSON>` or `<id> !<error>`.
/// Runs pycodestyle as an actual module so inspect.signature/register_check
/// sees the maintained module globals. No pycodestyle installation/network is
/// needed.
const SCRIPT: &str = r#"import json,sys,types
r=sys.stdin.buffer;w=sys.stdout
m=types.ModuleType('pycodestyle');m.__file__='<bundled-pycodestyle>';sys.modules[m.__name__]=m
exec(json.loads(r.readline()),m.__dict__)
m.DEFAULT_IGNORE=''
m.read_config=lambda options,*args:options
class Report(m.BaseReport):
 def __init__(self,options):
  super().__init__(options);self.items=[]
 def error(self,line,offset,text,check):
  code=super().error(line,offset,text,check)
  if code:self.items.append([line,offset,code,text[5:]])
  return code
for raw in r:
 data=json.loads(raw)
 try:
  style=m.StyleGuide(quiet=True,ignore=data['ignore'],max_line_length=data['max_length'],reporter=Report)
  checker=m.Checker(lines=data['source'].splitlines(True),options=style.options,report=style.options.reporter(style.options))
  checker.check_all()
  w.write('%d %s\n'%(data['id'],json.dumps(checker.report.items)))
 except Exception as error:
  w.write('%d !%s\n'%(data['id'],json.dumps(str(error))))
 w.flush()
"#;

struct Worker {
    interpreter: PathBuf,
    child: Child,
    tree: rustpy_core::process_tree::ProcessTree,
    input: ChildStdin,
    replies: mpsc::Receiver<Vec<u8>>,
    next: u64,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.tree.force(&mut self.child);
    }
}

enum Failure {
    Cancelled,
    /// The process is unusable (it exited, timed out or misbehaved).
    Broken(String),
}

impl Worker {
    fn start(interpreter: &Path) -> Result<Worker, String> {
        let mut command = rustpy_core::interpreter_launch::interpreter_command(interpreter);
        command
            .args(["-I", "-S", "-c", SCRIPT])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        rustpy_core::process_tree::ProcessTree::prepare(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Full pycodestyle backend unavailable: {error}"))?;
        STARTS.fetch_add(1, Ordering::Relaxed);
        let tree = match rustpy_core::process_tree::ProcessTree::new(&mut child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Full pycodestyle backend unavailable: {error}"));
            }
        };
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            tree.force(&mut child);
            return Err("Full pycodestyle backend unavailable: no pipes".into());
        };
        let (sender, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("pycodestyle replies".into())
            .spawn(move || {
                let mut output = std::io::BufReader::new(output);
                loop {
                    let mut line = Vec::new();
                    match (&mut output).take(REPLY_LIMIT).read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if sender.send(line).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        let code = serde_json::to_string(CODE).map_err(|error| error.to_string())?;
        if let Err(error) = writeln!(input, "{code}").and_then(|()| input.flush()) {
            tree.force(&mut child);
            return Err(format!("Full pycodestyle backend unavailable: {error}"));
        }
        Ok(Worker {
            interpreter: interpreter.to_path_buf(),
            child,
            tree,
            input,
            replies,
            next: 0,
        })
    }

    /// pycodestyle's findings for `source` as JSON. A cancelled check leaves
    /// the process running: its late reply is skipped by the next check.
    fn check(
        &mut self,
        source: &str,
        max_length: usize,
        ignore: &[String],
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, Failure> {
        self.next += 1;
        let id = self.next;
        let request = serde_json::json!({
            "id": id,
            "source": source,
            "max_length": max_length,
            "ignore": ignore,
        });
        let broken = |error: std::io::Error| {
            Failure::Broken(format!("Full pycodestyle backend unavailable: {error}"))
        };
        serde_json::to_writer(&mut self.input, &request)
            .map_err(std::io::Error::from)
            .and_then(|()| self.input.write_all(b"\n"))
            .and_then(|()| self.input.flush())
            .map_err(broken)?;
        let deadline = Instant::now() + DEADLINE;
        loop {
            if cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let line = match self.replies.recv_timeout(Duration::from_millis(10)) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(Failure::Broken(
                        "Full pycodestyle backend unavailable: the check timed out".into(),
                    ))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::Broken(
                        "Full pycodestyle backend unavailable: the checker exited".into(),
                    ))
                }
            };
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            let split = line.iter().position(|b| *b == b' ');
            let (reply, body) = match split {
                Some(at) => (&line[..at], &line[at + 1..]),
                None => (line, &line[line.len()..]),
            };
            let reply = std::str::from_utf8(reply)
                .ok()
                .and_then(|id| id.parse::<u64>().ok());
            match reply {
                Some(reply) if reply == id => {
                    return match body.strip_prefix(b"!") {
                        Some(error) => Err(Failure::Broken(format!(
                            "Full pycodestyle backend failed: {}",
                            serde_json::from_slice::<String>(error).unwrap_or_default()
                        ))),
                        None => Ok(body.to_vec()),
                    };
                }
                // The reply to a check that was cancelled.
                Some(reply) if reply < id => continue,
                _ => {
                    return Err(Failure::Broken(
                        "Full pycodestyle backend unavailable: invalid reply".into(),
                    ))
                }
            }
        }
    }
}

pub(super) fn run(
    file: &FileInfo,
    settings: &StyleInspections,
    max_length: usize,
    cancel: &CancellationToken,
) -> Result<Vec<Problem>, String> {
    if file.text.len() > 1024 * 1024 {
        return Err("Full style check exceeds the 1 MiB source budget".into());
    }
    let key = cache_key(file, settings, max_length);
    if let Some((_, problems)) = RESULTS
        .lock()
        .ok()
        .and_then(|results| results.iter().find(|(k, _)| *k == key).cloned())
    {
        return Ok(problems);
    }
    let interpreter = settings
        .interpreter
        .as_ref()
        .ok_or("Select a Python interpreter for full pycodestyle coverage")?;
    // A panic while checking leaves at worst a process to replace.
    let mut worker = WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cancel.check().map_err(|_| "Style check cancelled")?;
    if worker
        .as_ref()
        .is_some_and(|worker| worker.interpreter != *interpreter)
    {
        *worker = None;
    }
    if worker.is_none() {
        *worker = Some(Worker::start(interpreter)?);
    }
    let checked = worker.as_mut().expect("started").check(
        &file.text,
        max_length,
        &settings.pep8_ignore,
        cancel,
    );
    let stdout = match checked {
        Ok(stdout) => stdout,
        Err(Failure::Cancelled) => return Err("Style check cancelled".into()),
        Err(Failure::Broken(message)) => {
            *worker = None;
            return Err(message);
        }
    };
    drop(worker);
    let problems = decode(file, &stdout)?;
    if let Ok(mut results) = RESULTS.lock() {
        results.retain(|(k, _)| *k != key);
        if results.len() >= CACHED_RESULTS {
            results.remove(0);
        }
        results.push((key, problems.clone()));
    }
    Ok(problems)
}
fn decode(file: &FileInfo, stdout: &[u8]) -> Result<Vec<Problem>, String> {
    let entries: Vec<(usize, usize, String, String)> = serde_json::from_slice(stdout)
        .map_err(|error| format!("Invalid pycodestyle output: {error}"))?;
    let lines: Vec<&str> = file.text.split_inclusive('\n').collect();
    let mut starts = Vec::new();
    let mut offset = 0;
    for line in &lines {
        starts.push(offset);
        offset += line.len()
    }
    let mut out = Vec::new();
    for (line, column, code, message) in entries.into_iter().take(20000) {
        if line == 0
            || code.len() != 4
            || !matches!(code.as_bytes().first(), Some(b'E' | b'W'))
            || !code.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        {
            continue;
        }
        let Some(text) = lines.get(line - 1) else {
            continue;
        };
        let start = starts[line - 1]
            + text
                .char_indices()
                .nth(column)
                .map_or(text.trim_end_matches(['\r', '\n']).len(), |(offset, _)| {
                    offset
                });
        let end = file.text[start..]
            .chars()
            .next()
            .filter(|c| *c != '\n' && *c != '\r')
            .map_or(start, |c| start + c.len_utf8());
        out.push(Problem {
            diagnostic: Diagnostic::new(
                TextRange::new(ts(start), ts(end)),
                Severity::WeakWarning,
                format!("PEP8:{code}"),
                format!("PEP 8: {code} {message}"),
            ),
            fixes: Vec::new(),
        })
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn character_columns_are_translated_to_utf8_ranges_and_bad_records_decline() {
        let db = Analysis::for_project(std::path::Path::new("/project"));
        let id = db.set_file_text(std::path::Path::new("/project/main.py"), "π = 1\n");
        let file = db.file(id).unwrap();
        let problems = decode(
            &file,
            br#"[[1,2,"E225","spacing"],[0,0,"E225","invalid line"],[1,0,"evil","invalid code"]]"#,
        )
        .unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].diagnostic.range, TextRange::new(ts(3), ts(4)));
        assert!(decode(&file, b"not-json").is_err());
    }
    #[test]
    fn one_checker_process_serves_every_check_and_cancelled_replies_are_skipped() {
        let Some(interpreter) = crate::perf_tests::test_python() else {
            eprintln!("skipped: no Python");
            return;
        };
        let db = Analysis::for_project(std::path::Path::new("/project"));
        let settings = StyleInspections {
            interpreter: Some(interpreter),
            pep8_ignore: Vec::new(),
            ..Default::default()
        };
        let check = |text: &str, cancel: &CancellationToken| {
            let id = db.set_file_text(std::path::Path::new("/project/backend.py"), text);
            let file = db.file(id).unwrap();
            run(&file, &settings, 79, cancel)
        };
        let codes = |problems: Vec<Problem>| {
            problems
                .into_iter()
                .map(|p| (p.diagnostic.code.to_string(), p.diagnostic.range))
                .collect::<Vec<_>>()
        };
        let first = codes(
            check(
                "def f( value ):\n\treturn value+1  \n",
                &CancellationToken::new(),
            )
            .unwrap(),
        );
        for code in ["PEP8:E201", "PEP8:E202", "PEP8:W191", "PEP8:W291"] {
            assert!(
                first.iter().any(|(c, _)| c == code),
                "missing {code}: {first:?}"
            );
        }
        let started = processes_started();
        // A cancelled check: its reply arrives later and must not be taken
        // for the reply to the next check.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(check("x=1\n", &cancelled).is_err());
        {
            let mut worker = WORKER
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let worker = worker.as_mut().unwrap();
            // The request is sent before the cancellation is noticed.
            assert!(matches!(
                worker.check("y  = 2\n", 79, &[], &cancelled),
                Err(Failure::Cancelled)
            ));
        }
        let second = codes(check("a = 1 \nb=2\n", &CancellationToken::new()).unwrap());
        assert_eq!(
            second,
            vec![
                ("PEP8:W291".to_string(), TextRange::new(ts(5), ts(6))),
                ("PEP8:E225".to_string(), TextRange::new(ts(8), ts(9))),
            ]
        );
        assert_eq!(processes_started(), started, "no new checker process");
    }

    #[test]
    #[ignore = "final integration: set RUSTPY_TEST_PYTHON to a trusted Python 3.9+ executable"]
    fn bundled_pycodestyle_reports_full_whitespace_and_indentation_codes() {
        let interpreter = std::env::var_os("RUSTPY_TEST_PYTHON").expect("set RUSTPY_TEST_PYTHON");
        let db = Analysis::for_project(std::path::Path::new("/project"));
        let id = db.set_file_text(
            std::path::Path::new("/project/main.py"),
            "def f( value ):\n\treturn value+1  \n",
        );
        let file = db.file(id).unwrap();
        let settings = StyleInspections {
            interpreter: Some(interpreter.into()),
            pep8_ignore: Vec::new(),
            ..Default::default()
        };
        let problems = run(&file, &settings, 79, &CancellationToken::new()).unwrap();
        for code in ["PEP8:E201", "PEP8:E202", "PEP8:W191", "PEP8:W291"] {
            assert!(
                problems
                    .iter()
                    .any(|problem| problem.diagnostic.code == code),
                "missing {code}"
            );
        }
    }
}
