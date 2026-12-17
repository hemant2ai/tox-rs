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
            recreate: false,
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

#[test]
fn executes_real_world_factor_conditional_and_pre_post_matrix() {
    let root = temp_dir("real_matrix");
    let ini = r#"
[tox]
envlist = py{311,312}-core, lint

[testenv]
setenv =
    MODE = test
commands_pre =
    python -c "print('pre:{envname}')"
commands =
    py311: python -c "print('311:{env:MODE}')"
    py312: python -c "print('312:{env:MODE}')"
    lint: python -c "print('lint-ok')"
commands_post =
    python -c "print('post:{envname}')"

[testenv:lint]
skip_install = true
"#;
    fs::write(root.join("tox.ini"), ini).unwrap();
    let cfg = load_config(&root).unwrap();
    assert_eq!(cfg.envlist, vec!["py311-core", "py312-core", "lint"]);
    assert!(cfg.envs["lint"].skip_install);

    let results = run_matrix(
        &cfg,
        &RunOptions {
            root_dir: root.clone(),
            selected_envs: None,
            parallel: 3,
            dry_run: false,
            no_venv: true,
            recreate: false,
            posargs: vec![],
        },
    );
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.passed));
    assert!(results[0].stdout.contains("pre:py311-core"));
    assert!(results[0].stdout.contains("311:test"));
    assert!(results[0].stdout.contains("post:py311-core"));
    assert!(results[2].stdout.contains("lint-ok"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn isolates_host_secrets_unless_in_passenv_and_orders_depends() {
    let root = temp_dir("isolation_depends");
    env::set_var("TOX_RS_SECRET", "top_secret_value");
    env::set_var("TOX_RS_ALLOWED", "allowed_value");

    let ini = r#"
[tox]
envlist = report, step1

[testenv:step1]
passenv = TOX_RS_ALLOWED
commands =
    python -c "import os; print(os.environ.get('TOX_RS_SECRET', 'BLOCKED'), os.environ.get('TOX_RS_ALLOWED', ''))"

[testenv:report]
depends = step1
commands =
    python -c "print('report-after-step1')"
"#;
    fs::write(root.join("tox.ini"), ini).unwrap();
    let cfg = load_config(&root).unwrap();
    let results = run_matrix(
        &cfg,
        &RunOptions {
            root_dir: root.clone(),
            selected_envs: None,
            parallel: 2,
            dry_run: false,
            no_venv: true,
            recreate: false,
            posargs: vec![],
        },
    );
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.passed));
    // results[0] is report, results[1] is step1 (order preserved)
    assert_eq!(results[1].stdout.trim(), "BLOCKED allowed_value");
    assert_eq!(results[0].stdout.trim(), "report-after-step1");
    let _ = fs::remove_dir_all(&root);
}
