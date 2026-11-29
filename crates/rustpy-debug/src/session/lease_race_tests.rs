//! A launched debugger's port is chosen by the operating system. Whatever
//! another debug session holds when that happens must not reject it.
use super::*;

fn python_with_debugpy() -> Option<PathBuf> {
    let python = which::which("python3").ok()?;
    let probe = std::process::Command::new(&python)
        .args(["-c", "import debugpy"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !probe.status.success() {
        eprintln!("debugpy not installed; skipping");
        return None;
    }
    Some(python)
}

/// Launches a session, takes the endpoint its debugger published before the
/// session sees it, lets `occupy` register that port number for another
/// session, then lets the session connect.
fn launch_with_port_taken_meanwhile(
    id: u64,
    occupy: impl FnOnce(u16) -> crate::port::DebugPortLease,
) -> Option<(DebugSession, crate::port::DebugPortLease, u16)> {
    let python = python_with_debugpy()?;
    let directory = tempfile::tempdir().unwrap();
    let script = directory.path().join("raced.py");
    std::fs::write(&script, "value = 1\nprint(value)\n").unwrap();
    let mut config = RunConfig::for_script(&script);
    config.interpreter = Some(python);
    let mut breakpoints = HashMap::new();
    breakpoints.insert(script.clone(), vec![Breakpoint::new(2)]);
    let mut session = DebugSession::launch(
        id,
        &config,
        None,
        directory.path(),
        LaunchSetup {
            breakpoints,
            ..Default::default()
        },
    )
    .expect("launch");
    let address = session
        .endpoint
        .take()
        .unwrap()
        .incoming
        .recv_timeout(Duration::from_secs(20))
        .expect("endpoint published")
        .expect("endpoint valid");
    let port: u16 = address.rsplit_once(':').unwrap().1.parse().unwrap();
    let other = occupy(port);
    session.endpoint = Some(crate::bootstrap::PendingEndpoint::published(Ok(address)));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !session.is_stopped() {
        session.poll();
        if let DebugState::Failed(error) = &session.state {
            panic!("launch rejected its own endpoint: {error}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(session.is_stopped(), "state={:?}", session.state);
    assert_eq!(session._port_lease.port(), Some(port));
    drop(directory);
    Some((session, other, port))
}

#[test]
fn published_port_is_not_rejected_by_another_sessions_registration() {
    // A session still open on an endpoint that stopped listening, after which
    // the operating system gave the number to this launch's debugger.
    let Some((session, other, port)) = launch_with_port_taken_meanwhile(9300, |port| {
        crate::port::DebugPortLease::claim("127.0.0.1", port).expect("other session")
    }) else {
        return;
    };
    // The live session now owns it: a request for it is a real conflict, and
    // closing the stale session does not unregister it.
    drop(other);
    assert!(crate::port::is_leased(port));
    let conflict = crate::port::DebugPortLease::claim("localhost", port)
        .err()
        .expect("endpoint of a live session");
    assert!(conflict.to_string().contains("another debug session"));
    drop(session);
    assert!(!crate::port::is_leased(port));
}

#[test]
fn published_port_is_not_rejected_by_a_finished_launch() {
    // A finished launched session whose tab is still open.
    let Some((session, other, port)) = launch_with_port_taken_meanwhile(9301, |port| {
        crate::port::DebugPortLease::published("127.0.0.1", port)
    }) else {
        return;
    };
    drop(other);
    assert!(crate::port::is_leased(port));
    drop(session);
    assert!(!crate::port::is_leased(port));
}
