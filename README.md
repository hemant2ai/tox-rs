# `tox-rs` — `uv`-First, Zero-Bootstrap `tox.ini` Runner

> **Name Disambiguation:** This project is a Rust runner for Python's **`tox.ini`** test matrix. It is **not** `tox-rs/tox` (the toxcore P2P protocol in Rust).

A zero-dependency, single-binary Rust orchestrator for `tox.ini` and `[tool.tox]`: **no Python interpreter required to run the orchestrator itself, `uv`-first virtualenv/dependency setup, parallel execution, and `--json` CI reporting.**

---

## Why `tox-rs`?
Note: Python's `tox 4` already supports parallel execution via `tox run-parallel -p auto`. `tox-rs`'s differentiation is **removing Python from the orchestration layer** while delegating environment creation to `uv`:
- **Zero Python Bootstrap:** The runner itself is a single native binary—CI runners don't need `pip install tox` first.
- **`uv`-First Delegation:** Automatically uses `uv venv` and `uv pip install` when `uv` is on `PATH`, falling back to `python -m venv` + `pip`.
- **Parallel Matrix + JSON CI Output:** Runs `envlist` concurrently across OS threads (`-j <N>`) and emits structured `--json` results (`passed`, `exit_code`, `duration_ms`).
- **Real `tox.ini` & Native TOML Subset:** Parses `tox.ini` (`[tox]`, `envlist`, generative factors like `py{311,312}-django{42,50}`, factor-conditional `deps`/`commands` including `linux:`/`darwin:`/`win32:`, `[testenv*]`, `commands_pre`, `commands`, `commands_post`, `depends`, `setenv`, `passenv`, `changedir`, `skip_install`, `{toxinidir}`, `{envname}`, `{env:KEY:default}`, `{posargs}`) and `pyproject.toml` `[tool.tox]` (`legacy_tox_ini` or native `env_list` / `env_run_base` / `env.<name>` subset).
- **Environment Isolation & `PATH`:** Clears host environment variables (`env_clear`), passing only baseline OS runtime vars + `passenv` (with `*` prefix globs) + `setenv`, and prepends the virtualenv `bin/`/`Scripts\` directory to `PATH`.

---

## Quick Start

```bash
# Build release binary
cargo build --release

# List expanded environments
./target/release/tox-rs -l -r examples

# Dry-run with JSON output
./target/release/tox-rs --dry-run --json -r examples

# Run matrix (or --no-venv for fast command-only runs)
./target/release/tox-rs -r examples --no-venv --json

# Run specific environments and forward {posargs}
./target/release/tox-rs -e py311,lint -- -k test_auth
```

---

## Honest Scope & Semantic Differences (v0.3.0)
- **Packaging phase:** Unless `skip_install = true` or `--no-venv` is set, `tox-rs` installs the local project directly (`uv pip install .` / `pip install .`) when `pyproject.toml` or `setup.py` is present, rather than building an intermediate sdist tarball first. Projects relying on sdist-build validation should still run `tox` in CI.
- **Native TOML subset:** Custom parser supports `env_list`, `[tool.tox.env_run_base]`, and `[tool.tox.env.<name>]` (`deps`, `commands`), not full `tox 4` TOML conditional replacements.
- **Not yet implemented:** Python `tox` plugin hooks (`tox-gh-actions`, `tox-docker`).
