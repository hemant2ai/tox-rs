# `tox-rs` — Parallel Rust Runner for `tox.ini`

A zero-dependency, single-binary Rust replacement for the Python `tox` test matrix runner: **zero Python bootstrap overhead, parallel environment execution by default, optional `uv` delegation, and `--json` CI reporting.**

---

## Why `tox-rs`?
- **Zero Python Bootstrap:** The runner itself is a native Rust binary—no `pip install tox` needed to orchestrate your Python matrix.
- **Parallel by Default:** Runs `envlist` environments concurrently across OS threads (`-j <N>`), instead of sequentially.
- **Drop-In Config Support:** Parses `tox.ini` (`[tox]`, `envlist`, generative factors like `py{311,312}-django{42,50}`, factor-conditional `deps`/`commands` like `py311:` / `!py311:`, `[testenv*]`, `commands_pre`, `commands`, `commands_post`, `setenv`, `passenv`, `changedir`, `{toxinidir}`, `{envname}`, `{env:KEY:default}`, `{posargs}`), `pyproject.toml` `[tool.tox]` `legacy_tox_ini`, and native `[tool.tox]` (`env_list`, `env_run_base`, `env.<name>`).
- **`uv`-Aware:** Automatically uses `uv venv` and `uv pip install` when `uv` is on `PATH`, falling back to `python -m venv` + `pip`.
- **CI-Ready JSON:** `--json` outputs structured per-environment pass/fail, exit code, and wall-clock `duration_ms`.

---

## Quick Start

```bash
# Build release binary
cargo build --release

# List expanded environments
./target/release/tox-rs -l -r examples

# Dry-run with JSON output
./target/release/tox-rs --dry-run --json -r examples

# Run matrix in parallel (or --no-venv for fast command-only runs)
./target/release/tox-rs -r examples --no-venv --json

# Run specific environments and forward {posargs}
./target/release/tox-rs -e py311,lint -- -k test_auth
```

---

## Honest Scope (v0.1.0)
- **What works today:** `tox.ini` parsing, generative brace factor expansion, `{toxinidir}`/`{envname}`/`{envdir}`/`{envpython}`/`{posargs}` substitutions, `pyproject.toml` `legacy_tox_ini`, parallel OS-thread execution, `uv` / `venv` creation + `deps` installation, `--dry-run`, `--no-venv`, and `--json`.
- **Not yet implemented:** Python `tox` plugin hooks (`tox-gh-actions`, `tox-docker`), full TOML native `[tool.tox]` `env_run_base` tables (only `legacy_tox_ini` is supported in v0.1), and wheel packaging/PEP 517 build isolation.
