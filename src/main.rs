use std::env;
use std::path::PathBuf;
use std::process;
use std::thread;
use std::time::Instant;

use tox_rs::{load_config, results_to_json, run_matrix, RunOptions};

fn print_help() {
    println!(
        "tox-rs 0.3.0 — uv-first, zero-Python-bootstrap runner for tox.ini\n\n\
         USAGE:\n  tox-rs [OPTIONS] [-- POSARGS...]\n\n\
         OPTIONS:\n  \
         -e, --env <LIST>       Comma-separated environments to run (default: envlist)\n  \
         -l, --list             List expanded environments and exit\n  \
         -j, --parallel <N>     Max parallel worker threads (default: CPU count)\n  \
         -r, --root <DIR>       Project root containing tox.ini or pyproject.toml\n  \
         --dry-run              Print resolved commands without executing\n  \
         --no-venv              Skip virtualenv creation; run commands directly\n  \
         --recreate             Recreate virtualenvs from scratch\n  \
         --json                 Emit machine-readable JSON matrix report\n  \
         -h, --help             Show this help message"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut selected_envs: Option<Vec<String>> = None;
    let mut list_only = false;
    let mut dry_run = false;
    let mut no_venv = false;
    let mut recreate = false;
    let mut json_out = false;
    let mut root_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut parallel = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let mut posargs = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                posargs.extend(args[i + 1..].iter().cloned());
                break;
            }
            "-h" | "--help" => {
                print_help();
                return;
            }
            "-l" | "--list" => list_only = true,
            "--dry-run" => dry_run = true,
            "--no-venv" => no_venv = true,
            "--recreate" => recreate = true,
            "--json" => json_out = true,
            "-e" | "--env" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Missing value for -e/--env");
                    process::exit(2);
                }
                selected_envs = Some(
                    args[i]
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
            }
            "-j" | "--parallel" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Missing value for -j/--parallel");
                    process::exit(2);
                }
                parallel = args[i].parse().unwrap_or_else(|_| {
                    eprintln!("Invalid integer for --parallel: {}", args[i]);
                    process::exit(2);
                });
            }
            "-r" | "--root" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Missing value for -r/--root");
                    process::exit(2);
                }
                root_dir = PathBuf::from(&args[i]);
            }
            other => {
                eprintln!("Unknown argument: {}", other);
                process::exit(2);
            }
        }
        i += 1;
    }

    let cfg = match load_config(&root_dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tox-rs config error: {}", e);
            process::exit(1);
        }
    };

    if list_only {
        for e in &cfg.envlist {
            println!("{}", e);
        }
        return;
    }

    if let Some(sel) = &selected_envs {
        for name in sel {
            if !cfg.envs.contains_key(name) {
                eprintln!("Unknown environment '{}' (available: {:?})", name, cfg.envlist);
                process::exit(2);
            }
        }
    }

    let t0 = Instant::now();
    let results = run_matrix(
        &cfg,
        &RunOptions {
            root_dir,
            selected_envs,
            parallel,
            dry_run,
            no_venv,
            recreate,
            posargs,
        },
    );
    let total_ms = t0.elapsed().as_millis();

    if json_out {
        println!("{}", results_to_json(&results, total_ms));
    } else {
        for r in &results {
            let status = if r.passed { "OK" } else { "FAIL" };
            println!("[{}] {} ({}ms)", status, r.env, r.duration_ms);
            if !r.passed {
                if !r.stdout.is_empty() {
                    eprintln!("--- {} stdout ---\n{}", r.env, r.stdout);
                }
                if !r.stderr.is_empty() {
                    eprintln!("--- {} stderr ---\n{}", r.env, r.stderr);
                }
            }
        }
        println!("Finished {} environment(s) in {}ms", results.len(), total_ms);
    }

    if results.iter().any(|r| !r.passed) {
        process::exit(1);
    }
}
