use std::env;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use tox_rs::{load_config, results_to_json, run_matrix, RunOptions};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let p = env::temp_dir().join(format!("tox_rs_{}_{}", name, nanos));
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn runs_parallel_matrix_with_no_venv_and_json() {
    let root = temp_dir("matrix");
    let ini = r#"
[tox]
envlist = a, b, c

[testenv]
setenv =
    GREETING = hello
commands =
    python -c "import os; print(os.environ['GREETING'])"

[testenv:c]
setenv =
    GREETING = custom_c
commands =
    python -c "import os; print(os.environ['GREETING'])"
"#;
    fs::write(root.join("tox.ini"), ini).unwrap();
    let cfg = load_config(&root).unwrap();
    let results = run_matrix(
        &cfg,
        &RunOptions {
            root_dir: root.clone(),
            selected_envs: None,
            parallel: 3,
            dry_run: false,
            no_venv: true,
            posargs: vec![],
        },
    );
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.passed));
    assert_eq!(results[0].stdout.trim(), "hello");
    assert_eq!(results[2].stdout.trim(), "custom_c");

    let json = results_to_json(&results, 10);
    assert!(json.contains("\"all_passed\": true"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn loads_pyproject_legacy_tox_ini() {
    let root = temp_dir("pyproject");
    let toml = r#"
[project]
name = "demo"

[tool.tox]
legacy_tox_ini = """
[tox]
envlist = py311, py312

[testenv]
commands = python --version
"""
"#;
    fs::write(root.join("pyproject.toml"), toml).unwrap();
    let cfg = load_config(&root).unwrap();
    assert_eq!(cfg.envlist, vec!["py311", "py312"]);
    let _ = fs::remove_dir_all(&root);
}
