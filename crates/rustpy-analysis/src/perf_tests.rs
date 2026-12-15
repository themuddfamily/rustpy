//! The cost of analysing a small file: once, again unchanged, and again after
//! one-character edits, with the default inspections the IDE runs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustpy_core::CancellationToken;
use rustpy_semantic::db::Analysis;

use crate::file_analysis::{
    analyze_python, DictionaryActionPolicy, FileAnalysisOptions, StubSupplementPolicy,
};
use crate::inspections::{InspectionOptions, Problem};

const MAIN: &str = "import os\nimport sys\n\ndef main(name: str) -> None:\n    print(f\"Hello {name}\", os.getcwd(), sys.argv)\n\nmain(\"world\")\n";

/// A Python to run the checker with: `RUSTPY_TEST_PYTHON`, else `python3`
/// or `python` on the search path (the test is skipped without one).
pub(crate) fn test_python() -> Option<std::path::PathBuf> {
    std::env::var_os("RUSTPY_TEST_PYTHON")
        .map(Into::into)
        .or_else(|| {
            ["python3", "python"].iter().find_map(|name| {
                let found = std::env::var_os("PATH").and_then(|paths| {
                    std::env::split_paths(&paths)
                        .flat_map(|dir| [dir.join(name), dir.join(format!("{name}.exe"))])
                        .find(|path| path.is_file())
                })?;
                let works = std::process::Command::new(&found)
                    .args(["-I", "-S", "-c", "import json,types"])
                    .output()
                    .is_ok_and(|out| out.status.success());
                works.then_some(found)
            })
        })
}

fn project() -> (PathBuf, Analysis) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "rustpy-analysis-perf-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("main.py"), MAIN).unwrap();
    let db = Analysis::for_project(&root);
    (root, db)
}

fn analyze(
    db: &Analysis,
    path: &Path,
    text: &str,
) -> (Vec<Problem>, Vec<(&'static str, Duration)>) {
    let id = db.set_file_text(path, text);
    let file = db.file(id).unwrap();
    let mut inspections = InspectionOptions::default();
    // As in the IDE: the project interpreter runs the full PEP 8 check.
    inspections.style.interpreter = test_python();
    let dictionary = rustpy_spell::Dictionary::bundled();
    crate::phase_times::measure(|| {
        analyze_python(
            db,
            &file,
            &FileAnalysisOptions {
                inspections: &inspections,
                grammar: true,
                dictionary: Some(&dictionary),
                stub_supplements: StubSupplementPolicy::Include,
                dictionary_actions: DictionaryActionPolicy::IncludeSaveWord,
            },
            &CancellationToken::new(),
        )
        .unwrap()
    })
}

fn edits() -> Vec<String> {
    (0..6)
        .map(|i| MAIN.replace("world", &format!("world{}", "!".repeat(i + 1))))
        .collect()
}

/// Prints the phase table: `cargo test -p rustpy-analysis --release --lib
/// small_file_phase_table -- --ignored --nocapture`.
#[test]
#[ignore = "timing table; run by hand"]
fn small_file_phase_table() {
    let (root, db) = project();
    let path = root.join("main.py");
    let mut runs: Vec<(String, Vec<(&'static str, Duration)>)> = Vec::new();
    let start = Instant::now();
    let (_, phases) = analyze(&db, &path, MAIN);
    runs.push((
        format!("first ({} ms)", start.elapsed().as_millis()),
        phases,
    ));
    let (_, phases) = analyze(&db, &path, MAIN);
    runs.push(("unchanged".into(), phases));
    for (i, text) in edits().iter().enumerate() {
        let (_, phases) = analyze(&db, &path, text);
        runs.push((format!("edit {i}"), phases));
    }
    for (name, phases) in &runs {
        let total: Duration = phases.iter().map(|(_, t)| *t).sum();
        println!("{name}: {:.2} ms", total.as_secs_f64() * 1e3);
        for (phase, time) in phases {
            if time.as_micros() >= 50 {
                println!("    {phase:<24} {:>8.2} ms", time.as_secs_f64() * 1e3);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Re-analysing a small file after edits reads and parses no other file and
/// starts no process; the results equal those of a fresh database.
#[test]
fn analysing_an_edited_file_again_loads_nothing_and_starts_nothing() {
    let (root, db) = project();
    let path = root.join("main.py");
    analyze(&db, &path, MAIN);
    let loaded = db.loaded_files();
    assert!(
        loaded > 0,
        "the first run loads builtins and the imported stubs"
    );
    let started = crate::inspections::processes_started();
    for text in edits() {
        let (problems, _) = analyze(&db, &path, &text);
        assert_eq!(db.loaded_files(), loaded, "no file loaded for {text:?}");
        assert_eq!(
            crate::inspections::processes_started(),
            started,
            "no process started for {text:?}"
        );
        let fresh = Analysis::for_project(&root);
        let (expected, _) = analyze(&fresh, &path, &text);
        assert_eq!(problems, expected, "{text:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
