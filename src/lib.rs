//! tox-rs: Zero-Python-bootstrap, parallel Rust replacement for the Python `tox` matrix runner.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestEnvSpec {
    pub name: String,
    pub basepython: Option<String>,
    pub deps: Vec<String>,
    pub commands_pre: Vec<String>,
    pub commands: Vec<String>,
    pub commands_post: Vec<String>,
    pub setenv: HashMap<String, String>,
    pub passenv: Vec<String>,
    pub depends: Vec<String>,
    pub changedir: Option<String>,
    pub skip_install: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToxConfig {
    pub envlist: Vec<String>,
    pub envs: HashMap<String, TestEnvSpec>,
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub root_dir: PathBuf,
    pub selected_envs: Option<Vec<String>>,
    pub parallel: usize,
    pub dry_run: bool,
    pub no_venv: bool,
    pub recreate: bool,
    pub posargs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EnvResult {
    pub env: String,
    pub passed: bool,
    pub exit_code: i32,
    pub duration_ms: u128,
    pub used_uv: bool,
    pub commands_run: Vec<String>,
    pub stdout: String,
    pub stderr: String,
}

/// Expand generative brace expressions like `py{311,312}-django{42,50}`.
pub fn expand_factors(expr: &str) -> Vec<String> {
    let mut results = vec![String::new()];
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == '}') {
                let inner: String = chars[i + 1..i + 1 + close_rel].iter().collect();
                let alts: Vec<&str> = inner.split(',').map(|s| s.trim()).collect();
                let mut next = Vec::with_capacity(results.len() * alts.len());
                for prefix in &results {
                    for alt in &alts {
                        next.push(format!("{}{}", prefix, alt));
                    }
                }
                results = next;
                i += close_rel + 2;
                continue;
            }
        }
        for r in &mut results {
            r.push(chars[i]);
        }
        i += 1;
    }
    results
}

fn split_envlist(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '{' => {
                depth += 1;
                buf.push(ch);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                buf.push(ch);
            }
            ',' | '\n' if depth == 0 => {
                let trimmed = buf.trim();
                if !trimmed.is_empty() {
                    out.extend(expand_factors(trimmed));
                }
                buf.clear();
            }
            _ => buf.push(ch),
        }
    }
    let trimmed = buf.trim();
    if !trimmed.is_empty() {
        out.extend(expand_factors(trimmed));
    }
    out
}

fn parse_ini_sections(raw: &str) -> HashMap<String, HashMap<String, String>> {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current_sec = String::new();
    let mut current_key: Option<String> = None;

    for raw_line in raw.lines() {
        let line_no_cr = raw_line.trim_end_matches('\r');
        let trimmed = line_no_cr.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            current_sec = trimmed[1..trimmed.len() - 1].trim().to_string();
            sections.entry(current_sec.clone()).or_default();
            current_key = None;
            continue;
        }
        let is_indented = line_no_cr.starts_with(' ') || line_no_cr.starts_with('\t');
        if is_indented {
            if let Some(k) = &current_key {
                if let Some(sec_map) = sections.get_mut(&current_sec) {
                    let entry = sec_map.entry(k.clone()).or_default();
                    if !entry.is_empty() {
                        entry.push('\n');
                    }
                    entry.push_str(trimmed);
                }
                continue;
            }
        }
        if let Some(eq_idx) = trimmed.find('=') {
            let k = trimmed[..eq_idx].trim().to_string();
            let v = trimmed[eq_idx + 1..].trim().to_string();
            sections.entry(current_sec.clone()).or_default().insert(k.clone(), v);
            current_key = Some(k);
        }
    }
    sections
}

fn parse_lines_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.to_string())
        .collect()
}

fn parse_setenv(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in parse_lines_list(raw) {
        if let Some(idx) = line.find('=') {
            map.insert(line[..idx].trim().to_string(), line[idx + 1..].trim().to_string());
        }
    }
    map
}

fn parse_passenv(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn matches_factor_condition(cond: &str, env_factors: &[&str]) -> bool {
    // Supports `py311`, `py311,py312` (OR across commas), `py311-django42` (AND across hyphens), and `!lint`.
    for branch in cond.split(',') {
        let b = branch.trim();
        if b.is_empty() {
            continue;
        }
        let all_parts_match = b.split('-').all(|part| {
            let p = part.trim();
            if let Some(neg) = p.strip_prefix('!') {
                !env_factors.contains(&neg)
            } else {
                env_factors.contains(&p)
            }
        });
        if all_parts_match {
            return true;
        }
    }
    false
}

fn current_platform_factor() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn filter_factor_lines(lines: Vec<String>, env_name: &str) -> Vec<String> {
    let mut env_factors: Vec<&str> = env_name.split('-').collect();
    env_factors.push(current_platform_factor());
    let mut out = Vec::new();
    for line in lines {
        if let Some(colon_idx) = line.find(':') {
            let prefix = line[..colon_idx].trim();
            let rest = &line[colon_idx + 1..];
            let looks_like_factor = !prefix.is_empty()
                && !rest.starts_with("//")
                && prefix.len() <= 40
                && !matches!(prefix, "http" | "https" | "C" | "D")
                && prefix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ',' | '!' | '.'));
            if looks_like_factor {
                if matches_factor_condition(prefix, &env_factors) {
                    let val = line[colon_idx + 1..].trim();
                    if !val.is_empty() {
                        out.push(val.to_string());
                    }
                }
                continue;
            }
        }
        out.push(line);
    }
    out
}

fn apply_env_section(spec: &mut TestEnvSpec, kv: &HashMap<String, String>) {
    if let Some(bp) = kv.get("basepython") {
        spec.basepython = Some(bp.clone());
    }
    if let Some(deps) = kv.get("deps") {
        spec.deps = filter_factor_lines(parse_lines_list(deps), &spec.name);
    }
    if let Some(pre) = kv.get("commands_pre") {
        spec.commands_pre = filter_factor_lines(parse_lines_list(pre), &spec.name);
    }
    if let Some(cmds) = kv.get("commands") {
        spec.commands = filter_factor_lines(parse_lines_list(cmds), &spec.name);
    }
    if let Some(post) = kv.get("commands_post") {
        spec.commands_post = filter_factor_lines(parse_lines_list(post), &spec.name);
    }
    if let Some(se) = kv.get("setenv").or_else(|| kv.get("set_env")) {
        spec.setenv.extend(parse_setenv(se));
    }
    if let Some(pe) = kv.get("passenv").or_else(|| kv.get("pass_env")) {
        spec.passenv.extend(parse_passenv(pe));
    }
    if let Some(deps_env) = kv.get("depends") {
        spec.depends.extend(parse_passenv(deps_env));
    }
    if let Some(cd) = kv.get("changedir") {
        spec.changedir = Some(cd.clone());
    }
    if let Some(si) = kv.get("skip_install") {
        spec.skip_install = si.eq_ignore_ascii_case("true");
    }
}

/// Parse a `tox.ini` string into a `ToxConfig`.
pub fn parse_tox_ini(raw: &str) -> Result<ToxConfig, String> {
    let sections = parse_ini_sections(raw);
    let tox_sec = sections
        .get("tox")
        .ok_or_else(|| "Missing [tox] section in tox.ini".to_string())?;
    let raw_envlist = tox_sec
        .get("envlist")
        .ok_or_else(|| "Missing 'envlist' in [tox] section".to_string())?;
    let envlist = split_envlist(raw_envlist);
    if envlist.is_empty() {
        return Err("Expanded envlist is empty".to_string());
    }

    let defaults = sections.get("testenv").cloned().unwrap_or_default();
    let mut envs = HashMap::new();

    for env_name in &envlist {
        let mut spec = TestEnvSpec {
            name: env_name.clone(),
            basepython: None,
            deps: Vec::new(),
            commands_pre: Vec::new(),
            commands: Vec::new(),
            commands_post: Vec::new(),
            setenv: HashMap::new(),
            passenv: Vec::new(),
            depends: Vec::new(),
            changedir: None,
            skip_install: false,
        };
        apply_env_section(&mut spec, &defaults);

        let specific_key = format!("testenv:{}", env_name);
        if let Some(specific) = sections.get(&specific_key) {
            apply_env_section(&mut spec, specific);
        }
        envs.insert(env_name.clone(), spec);
    }

    Ok(ToxConfig { envlist, envs })
}

/// Load `tox.ini` or `[tool.tox]` `legacy_tox_ini` from `pyproject.toml`.
pub fn load_config(root: &Path) -> Result<ToxConfig, String> {
    let ini_path = root.join("tox.ini");
    if ini_path.exists() {
        let raw = fs::read_to_string(&ini_path).map_err(|e| format!("Failed to read tox.ini: {}", e))?;
        return parse_tox_ini(&raw);
    }
    let pyproject = root.join("pyproject.toml");
    if pyproject.exists() {
        let raw = fs::read_to_string(&pyproject).map_err(|e| format!("Failed to read pyproject.toml: {}", e))?;
        if let Some(extracted) = extract_legacy_tox_ini(&raw) {
            return parse_tox_ini(&extracted);
        }
        if let Some(native_cfg) = parse_native_pyproject_tox(&raw)? {
            return Ok(native_cfg);
        }
    }
    Err(format!("No tox.ini or [tool.tox] found in {}", root.display()))
}

fn parse_toml_string_array(raw: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_str: Option<char> = None;
    for ch in raw.chars() {
        match (in_str, ch) {
            (None, '"') | (None, '\'') => {
                in_str = Some(ch);
                cur.clear();
            }
            (Some(q), c) if c == q => {
                in_str = None;
                items.push(cur.clone());
            }
            (Some(_), c) => cur.push(c),
            _ => {}
        }
    }
    items
}

fn parse_native_pyproject_tox(toml_raw: &str) -> Result<Option<ToxConfig>, String> {
    if !toml_raw.contains("[tool.tox]") {
        return Ok(None);
    }
    let mut current_sec = String::new();
    let mut envlist: Vec<String> = Vec::new();
    let mut base_deps: Vec<String> = Vec::new();
    let mut base_cmds: Vec<String> = Vec::new();
    let mut env_overrides: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();

    let lines: Vec<&str> = toml_raw.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.is_empty() || t.starts_with('#') {
            i += 1;
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            current_sec = t[1..t.len() - 1].trim().to_string();
            i += 1;
            continue;
        }
        if current_sec.starts_with("tool.tox") {
            if let Some(eq) = t.find('=') {
                let k = t[..eq].trim();
                let mut val = t[eq + 1..].trim().to_string();
                while val.starts_with('[') && !val.contains(']') && i + 1 < lines.len() {
                    i += 1;
                    val.push(' ');
                    val.push_str(lines[i].trim());
                }
                if current_sec == "tool.tox" && k == "env_list" {
                    for item in parse_toml_string_array(&val) {
                        envlist.extend(expand_factors(&item));
                    }
                } else if current_sec == "tool.tox.env_run_base" {
                    if k == "deps" {
                        base_deps = parse_toml_string_array(&val);
                    } else if k == "commands" {
                        let parts = parse_toml_string_array(&val);
                        if !parts.is_empty() {
                            base_cmds.push(parts.join(" "));
                        }
                    }
                } else if let Some(ename) = current_sec.strip_prefix("tool.tox.env.") {
                    let entry = env_overrides.entry(ename.to_string()).or_default();
                    if k == "deps" {
                        entry.0 = parse_toml_string_array(&val);
                    } else if k == "commands" {
                        let parts = parse_toml_string_array(&val);
                        if !parts.is_empty() {
                            entry.1.push(parts.join(" "));
                        }
                    }
                }
            }
        }
        i += 1;
    }

    if envlist.is_empty() {
        return Ok(None);
    }

    let mut envs = HashMap::new();
    for env_name in &envlist {
        let ov = env_overrides.get(env_name);
        let deps = ov.map(|o| if o.0.is_empty() { base_deps.clone() } else { o.0.clone() }).unwrap_or_else(|| base_deps.clone());
        let cmds = ov.map(|o| if o.1.is_empty() { base_cmds.clone() } else { o.1.clone() }).unwrap_or_else(|| base_cmds.clone());
        envs.insert(
            env_name.clone(),
            TestEnvSpec {
                name: env_name.clone(),
                basepython: None,
                deps: filter_factor_lines(deps, env_name),
                commands_pre: Vec::new(),
                commands: filter_factor_lines(cmds, env_name),
                commands_post: Vec::new(),
                setenv: HashMap::new(),
                passenv: Vec::new(),
                depends: Vec::new(),
                changedir: None,
                skip_install: false,
            },
        );
    }
    Ok(Some(ToxConfig { envlist, envs }))
}

fn extract_legacy_tox_ini(toml_raw: &str) -> Option<String> {
    let marker = "legacy_tox_ini";
    let idx = toml_raw.find(marker)?;
    let after = &toml_raw[idx + marker.len()..];
    for delim in ["\"\"\"", "'''"] {
        if let Some(start) = after.find(delim) {
            let rest = &after[start + delim.len()..];
            if let Some(end) = rest.find(delim) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

pub fn substitute_vars(
    cmd: &str,
    toxinidir: &Path,
    envname: &str,
    envdir: &Path,
    envpython: &str,
    posargs: &[String],
    setenv: &HashMap<String, String>,
) -> String {
    let pos_joined = posargs.join(" ");
    let mut out = cmd
        .replace("{toxinidir}", &toxinidir.to_string_lossy())
        .replace("{envname}", envname)
        .replace("{envdir}", &envdir.to_string_lossy())
        .replace("{envpython}", envpython)
        .replace("{posargs}", &pos_joined);

    // Support `{posargs:default}`
    while let Some(start) = out.find("{posargs:") {
        if let Some(end_rel) = out[start..].find('}') {
            let default_val = &out[start + "{posargs:".len()..start + end_rel];
            let repl = if posargs.is_empty() { default_val.to_string() } else { pos_joined.clone() };
            out.replace_range(start..start + end_rel + 1, &repl);
        } else {
            break;
        }
    }

    // Support `{env:KEY}` and `{env:KEY:default}`
    while let Some(start) = out.find("{env:") {
        if let Some(end_rel) = out[start..].find('}') {
            let inner = &out[start + "{env:".len()..start + end_rel];
            let (key, default_val) = match inner.find(':') {
                Some(c) => (&inner[..c], &inner[c + 1..]),
                None => (inner, ""),
            };
            let repl = setenv
                .get(key)
                .cloned()
                .or_else(|| env::var(key).ok())
                .unwrap_or_else(|| default_val.to_string());
            out.replace_range(start..start + end_rel + 1, &repl);
        } else {
            break;
        }
    }
    out
}

fn split_shell_words(cmd: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(&next) = chars.peek() {
                    if matches!(next, '"' | '\\' | '$') {
                        cur.push(chars.next().unwrap());
                    } else {
                        cur.push('\\');
                    }
                } else {
                    cur.push('\\');
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            (None, '"') | (None, '\'') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    words.push(cur.clone());
                    cur.clear();
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn has_command(bin: &str) -> bool {
    Command::new(bin)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn resolve_base_python(spec: &TestEnvSpec) -> String {
    if let Some(bp) = &spec.basepython {
        return bp.clone();
    }
    if has_command("python") {
        return "python".to_string();
    }
    if has_command("python3") {
        return "python3".to_string();
    }
    "python".to_string()
}

fn venv_python_path(envdir: &Path) -> PathBuf {
    if cfg!(windows) {
        envdir.join("Scripts").join("python.exe")
    } else {
        envdir.join("bin").join("python")
    }
}

fn run_single_env(spec: &TestEnvSpec, opts: &RunOptions, use_uv: bool) -> EnvResult {
    let t0 = Instant::now();
    let envdir = opts.root_dir.join(".tox-rs").join(&spec.name);
    let base_py = resolve_base_python(spec);
    let py_in_env = if opts.no_venv {
        base_py.clone()
    } else {
        venv_python_path(&envdir).to_string_lossy().to_string()
    };

    let all_raw_cmds: Vec<&String> = spec
        .commands_pre
        .iter()
        .chain(spec.commands.iter())
        .chain(spec.commands_post.iter())
        .collect();
    let resolved_cmds: Vec<String> = all_raw_cmds
        .iter()
        .map(|c| substitute_vars(c, &opts.root_dir, &spec.name, &envdir, &py_in_env, &opts.posargs, &spec.setenv))
        .collect();

    if opts.dry_run {
        return EnvResult {
            env: spec.name.clone(),
            passed: true,
            exit_code: 0,
            duration_ms: t0.elapsed().as_millis(),
            used_uv: false,
            commands_run: resolved_cmds,
            stdout: String::new(),
            stderr: String::new(),
        };
    }

    let mut out_log = String::new();
    let mut err_log = String::new();
    let mut used_uv_flag = false;

    if !opts.no_venv {
        if opts.recreate && envdir.exists() {
            fs::remove_dir_all(&envdir).ok();
        }
        if !venv_python_path(&envdir).exists() {
            fs::create_dir_all(opts.root_dir.join(".tox-rs")).ok();
            let venv_out = if use_uv {
                used_uv_flag = true;
                let mut uv_cmd = Command::new("uv");
                uv_cmd.arg("venv").arg(&envdir);
                if let Some(bp) = &spec.basepython {
                    uv_cmd.arg("--python").arg(bp);
                }
                uv_cmd.current_dir(&opts.root_dir).output()
            } else {
                Command::new(&base_py)
                    .arg("-m")
                    .arg("venv")
                    .arg(&envdir)
                    .current_dir(&opts.root_dir)
                    .output()
            };
            match venv_out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: o.status.code().unwrap_or(1),
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::from_utf8_lossy(&o.stdout).to_string(),
                        stderr: String::from_utf8_lossy(&o.stderr).to_string(),
                    };
                }
                Err(e) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: 1,
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::new(),
                        stderr: format!("Failed to create venv: {}", e),
                    };
                }
            }
        }

        if !spec.deps.is_empty() {
            let dep_out = if use_uv {
                used_uv_flag = true;
                Command::new("uv")
                    .arg("pip")
                    .arg("install")
                    .arg("--python")
                    .arg(&py_in_env)
                    .args(&spec.deps)
                    .current_dir(&opts.root_dir)
                    .output()
            } else {
                Command::new(&py_in_env)
                    .arg("-m")
                    .arg("pip")
                    .arg("install")
                    .args(&spec.deps)
                    .current_dir(&opts.root_dir)
                    .output()
            };
            match dep_out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: o.status.code().unwrap_or(1),
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::from_utf8_lossy(&o.stdout).to_string(),
                        stderr: String::from_utf8_lossy(&o.stderr).to_string(),
                    };
                }
                Err(e) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: 1,
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::new(),
                        stderr: format!("Failed to install deps: {}", e),
                    };
                }
            }
        }

        let has_pkg = opts.root_dir.join("pyproject.toml").exists() || opts.root_dir.join("setup.py").exists();
        if !spec.skip_install && has_pkg {
            let pkg_out = if use_uv {
                used_uv_flag = true;
                Command::new("uv")
                    .arg("pip")
                    .arg("install")
                    .arg("--python")
                    .arg(&py_in_env)
                    .arg(".")
                    .current_dir(&opts.root_dir)
                    .output()
            } else {
                Command::new(&py_in_env)
                    .arg("-m")
                    .arg("pip")
                    .arg("install")
                    .arg(".")
                    .current_dir(&opts.root_dir)
                    .output()
            };
            match pkg_out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: o.status.code().unwrap_or(1),
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::from_utf8_lossy(&o.stdout).to_string(),
                        stderr: String::from_utf8_lossy(&o.stderr).to_string(),
                    };
                }
                Err(e) => {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: 1,
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: String::new(),
                        stderr: format!("Failed to install local package: {}", e),
                    };
                }
            }
        }
    }

    let workdir = match &spec.changedir {
        Some(cd) => opts.root_dir.join(cd),
        None => opts.root_dir.clone(),
    };

    for cmd_str in &resolved_cmds {
        let parts = split_shell_words(cmd_str);
        if parts.is_empty() {
            continue;
        }
        let mut prog = parts[0].clone();
        if !opts.no_venv && (prog == "python" || prog == "python3") {
            prog = py_in_env.clone();
        } else if !opts.no_venv {
            let bin_candidate = if cfg!(windows) {
                envdir.join("Scripts").join(format!("{}.exe", prog))
            } else {
                envdir.join("bin").join(&prog)
            };
            if bin_candidate.exists() {
                prog = bin_candidate.to_string_lossy().to_string();
            }
        }

        let mut command = Command::new(&prog);
        command.args(&parts[1..]).current_dir(&workdir).env_clear();

        // tox-compatible baseline OS runtime vars (never leaks arbitrary host secrets)
        const DEFAULT_PASSENV: &[&str] = &[
            "PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "TEMP", "TMP",
            "LOCALAPPDATA", "APPDATA",
            "HOME", "USERPROFILE", "LANG", "LC_ALL", "SSL_CERT_FILE", "SSL_CERT_DIR",
        ];
        for k in DEFAULT_PASSENV {
            if let Ok(val) = env::var(k) {
                command.env(k, val);
            }
        }
        for pat in &spec.passenv {
            if let Some(prefix) = pat.strip_suffix('*') {
                for (k, v) in env::vars() {
                    if k.starts_with(prefix) {
                        command.env(k, v);
                    }
                }
            } else if let Ok(val) = env::var(pat) {
                command.env(pat, val);
            }
        }
        if !opts.no_venv {
            let venv_bin = if cfg!(windows) { envdir.join("Scripts") } else { envdir.join("bin") };
            let sep = if cfg!(windows) { ";" } else { ":" };
            let existing_path = env::var("PATH").unwrap_or_default();
            command.env("PATH", format!("{}{}{}", venv_bin.display(), sep, existing_path));
            command.env("VIRTUAL_ENV", &envdir);
        }
        for (k, v) in &spec.setenv {
            command.env(k, v);
        }

        match command.output() {
            Ok(o) => {
                out_log.push_str(&String::from_utf8_lossy(&o.stdout));
                err_log.push_str(&String::from_utf8_lossy(&o.stderr));
                if !o.status.success() {
                    return EnvResult {
                        env: spec.name.clone(),
                        passed: false,
                        exit_code: o.status.code().unwrap_or(1),
                        duration_ms: t0.elapsed().as_millis(),
                        used_uv: used_uv_flag,
                        commands_run: resolved_cmds,
                        stdout: out_log,
                        stderr: err_log,
                    };
                }
            }
            Err(e) => {
                err_log.push_str(&format!("Failed to execute '{}': {}", prog, e));
                return EnvResult {
                    env: spec.name.clone(),
                    passed: false,
                    exit_code: 1,
                    duration_ms: t0.elapsed().as_millis(),
                    used_uv: used_uv_flag,
                    commands_run: resolved_cmds,
                    stdout: out_log,
                    stderr: err_log,
                };
            }
        }
    }

    EnvResult {
        env: spec.name.clone(),
        passed: true,
        exit_code: 0,
        duration_ms: t0.elapsed().as_millis(),
        used_uv: used_uv_flag,
        commands_run: resolved_cmds,
        stdout: out_log,
        stderr: err_log,
    }
}

/// Run selected environments in dependency-aware waves (`depends`), parallelizing within each wave.
pub fn run_matrix(cfg: &ToxConfig, opts: &RunOptions) -> Vec<EnvResult> {
    let target_names: Vec<String> = match &opts.selected_envs {
        Some(sel) => sel.clone(),
        None => cfg.envlist.clone(),
    };
    let specs: Vec<TestEnvSpec> = target_names
        .iter()
        .filter_map(|name| cfg.envs.get(name).cloned())
        .collect();

    let use_uv = !opts.dry_run && !opts.no_venv && has_command("uv");
    let selected_set: std::collections::HashSet<String> = specs.iter().map(|s| s.name.clone()).collect();
    let mut completed: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut remaining: Vec<(usize, TestEnvSpec)> = specs.into_iter().enumerate().collect();
    let mut ordered_results: Vec<(usize, EnvResult)> = Vec::with_capacity(remaining.len());

    while !remaining.is_empty() {
        let mut wave = Vec::new();
        let mut next_remaining = Vec::new();
        for item in remaining {
            let deps_met = item
                .1
                .depends
                .iter()
                .filter(|d| selected_set.contains(*d))
                .all(|d| completed.contains(d));
            if deps_met {
                wave.push(item);
            } else {
                next_remaining.push(item);
            }
        }
        if wave.is_empty() {
            // Cyclic dependency detected; fail remaining environments explicitly
            for (idx, sp) in next_remaining {
                ordered_results.push((
                    idx,
                    EnvResult {
                        env: sp.name,
                        passed: false,
                        exit_code: 1,
                        duration_ms: 0,
                        used_uv: false,
                        commands_run: Vec::new(),
                        stdout: String::new(),
                        stderr: "Cyclic `depends` configuration detected".to_string(),
                    },
                ));
            }
            break;
        }

        let workers = opts.parallel.max(1).min(wave.len().max(1));
        let next_idx = Mutex::new(0usize);
        let wave_results: Mutex<Vec<(usize, EnvResult)>> = Mutex::new(Vec::with_capacity(wave.len()));

        thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let pos = {
                        let mut guard = next_idx.lock().unwrap();
                        let cur = *guard;
                        if cur >= wave.len() {
                            return;
                        }
                        *guard += 1;
                        cur
                    };
                    let (orig_idx, ref sp) = wave[pos];
                    let res = run_single_env(sp, opts, use_uv);
                    wave_results.lock().unwrap().push((orig_idx, res));
                });
            }
        });

        for (idx, res) in wave_results.into_inner().unwrap() {
            completed.insert(res.env.clone());
            ordered_results.push((idx, res));
        }
        remaining = next_remaining;
    }

    ordered_results.sort_by_key(|(i, _)| *i);
    ordered_results.into_iter().map(|(_, r)| r).collect()
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn results_to_json(results: &[EnvResult], total_ms: u128) -> String {
    let all_passed = results.iter().all(|r| r.passed);
    let mut items = Vec::with_capacity(results.len());
    for r in results {
        let cmds: Vec<String> = r.commands_run.iter().map(|c| json_escape(c)).collect();
        items.push(format!(
            "    {{\"env\":{},\"passed\":{},\"exit_code\":{},\"duration_ms\":{},\"used_uv\":{},\"commands\":[{}]}}",
            json_escape(&r.env),
            r.passed,
            r.exit_code,
            r.duration_ms,
            r.used_uv,
            cmds.join(",")
        ));
    }
    format!(
        "{{\n  \"all_passed\": {},\n  \"total_ms\": {},\n  \"results\": [\n{}\n  ]\n}}",
        all_passed,
        total_ms,
        items.join(",\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_generative_factors() {
        let got = expand_factors("py{311,312}-django{42,50}");
        assert_eq!(got, vec!["py311-django42", "py311-django50", "py312-django42", "py312-django50"]);
    }

    #[test]
    fn parses_tox_ini_and_overrides() {
        let ini = r#"
[tox]
envlist = py{311,312}, lint

[testenv]
deps = pytest
commands = pytest -q

[testenv:lint]
deps = ruff
commands = ruff check .
"#;
        let cfg = parse_tox_ini(ini).unwrap();
        assert_eq!(cfg.envlist, vec!["py311", "py312", "lint"]);
        assert_eq!(cfg.envs["py311"].commands, vec!["pytest -q"]);
        assert_eq!(cfg.envs["lint"].deps, vec!["ruff"]);
        assert_eq!(cfg.envs["lint"].commands, vec!["ruff check ."]);
    }

    #[test]
    fn filters_factor_conditions_and_env_substitutions() {
        let ini = r#"
[tox]
envlist = py311-django42, py312-django50

[testenv]
deps =
    pytest
    django42: Django>=4.2,<4.3
    django50: Django>=5.0,<5.1
commands_pre =
    python -c "print('pre')"
commands =
    py311: pytest -m fast
    !py311: pytest
commands_post =
    python -c "print('post')"
"#;
        let cfg = parse_tox_ini(ini).unwrap();
        assert_eq!(cfg.envs["py311-django42"].deps, vec!["pytest", "Django>=4.2,<4.3"]);
        assert_eq!(cfg.envs["py311-django42"].commands, vec!["pytest -m fast"]);
        assert_eq!(cfg.envs["py312-django50"].deps, vec!["pytest", "Django>=5.0,<5.1"]);
        assert_eq!(cfg.envs["py312-django50"].commands, vec!["pytest"]);
        assert_eq!(cfg.envs["py311-django42"].commands_pre, vec!["python -c \"print('pre')\""]);
        assert_eq!(cfg.envs["py311-django42"].commands_post, vec!["python -c \"print('post')\""]);
    }

    #[test]
    fn substitutes_posargs_env_and_paths() {
        let root = PathBuf::from("/repo");
        let envdir = PathBuf::from("/repo/.tox-rs/py312");
        let mut se = HashMap::new();
        se.insert("MY_VAR".to_string(), "val1".to_string());
        let s = substitute_vars(
            "pytest {posargs:tests} --root {toxinidir} --env {envname} {env:MY_VAR:def} {env:MISSING:fallback}",
            &root,
            "py312",
            &envdir,
            "python",
            &[],
            &se,
        );
        assert_eq!(s, "pytest tests --root /repo --env py312 val1 fallback");
        let s2 = substitute_vars("pytest {posargs:tests}", &root, "py312", &envdir, "python", &["tests/unit".into()], &se);
        assert_eq!(s2, "pytest tests/unit");
    }

    #[test]
    fn parses_native_pyproject_toml_tox() {
        let toml = r#"
[tool.tox]
env_list = ["py{311,312}", "lint"]

[tool.tox.env_run_base]
deps = ["pytest"]
commands = ["pytest", "-q"]

[tool.tox.env.lint]
deps = ["ruff"]
commands = ["ruff", "check", "."]
"#;
        let cfg = parse_native_pyproject_tox(toml).unwrap().unwrap();
        assert_eq!(cfg.envlist, vec!["py311", "py312", "lint"]);
        assert_eq!(cfg.envs["py311"].commands, vec!["pytest -q"]);
        assert_eq!(cfg.envs["lint"].commands, vec!["ruff check ."]);
    }

    #[test]
    fn preserves_git_urls_and_scheme_urls_in_deps() {
        let ini = r#"
[tox]
envlist = py312

[testenv]
deps =
    git+https://github.com/org/repo.git
    py312: pytest>=8.0
commands =
    pytest
"#;
        let cfg = parse_tox_ini(ini).unwrap();
        assert_eq!(cfg.envs["py312"].deps, vec!["git+https://github.com/org/repo.git", "pytest>=8.0"]);
    }
}
