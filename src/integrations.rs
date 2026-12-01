//! One-click MCP setup for AI clients: Claude Code, Claude Desktop, Codex,
//! Cursor, Windsurf and Antigravity (agy). Each client's own config format is edited in
//! place; other settings are kept and a `.bak` copy is written first.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SERVER: &str = "burrow";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// The client doesn't seem to be installed on this computer.
    Missing,
    NotAdded,
    Added,
    /// Added, but pointing at another copy of Burrow.
    Outdated,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Client {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
    Windsurf,
    Antigravity,
}

pub const ALL: [Client; 6] = [Client::ClaudeCode, Client::ClaudeDesktop, Client::Codex, Client::Cursor, Client::Windsurf, Client::Antigravity];

impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Client::ClaudeCode => "Claude Code",
            Client::ClaudeDesktop => "Claude Desktop",
            Client::Codex => "Codex",
            Client::Cursor => "Cursor",
            Client::Windsurf => "Windsurf",
            Client::Antigravity => "Antigravity (agy)",
        }
    }

    pub fn status(self, exe: &str) -> Status {
        let r = match self {
            Client::ClaudeCode => claude_code_status(exe),
            Client::Codex => codex_status(exe),
            _ => json_status(&self.json_files(), exe),
        };
        r.unwrap_or(Status::Missing)
    }

    pub fn add(self, exe: &str) -> Result<()> {
        match self {
            Client::ClaudeCode => {
                let _ = claude(&["mcp", "remove", SERVER, "-s", "user"]);
                let out = claude(&["mcp", "add", SERVER, "-s", "user", "--", exe, "--mcp"])?;
                if !out.status.success() {
                    bail!("claude mcp add failed: {}", String::from_utf8_lossy(&out.stderr).trim());
                }
                Ok(())
            }
            Client::Codex => codex_write(Some(exe)),
            _ => {
                let files = self.json_files();
                if files.is_empty() {
                    bail!("{} is not installed", self.name());
                }
                for f in files {
                    json_write(&f, Some(exe))?;
                }
                Ok(())
            }
        }
    }

    pub fn remove(self) -> Result<()> {
        match self {
            Client::ClaudeCode => {
                claude(&["mcp", "remove", SERVER, "-s", "user"])?;
                Ok(())
            }
            Client::Codex => codex_write(None),
            _ => {
                for f in self.json_files() {
                    json_write(&f, None)?;
                }
                Ok(())
            }
        }
    }

    /// Config files for clients that use the common `{"mcpServers": {...}}` JSON shape.
    /// Only returns files for clients that are installed.
    fn json_files(self) -> Vec<PathBuf> {
        let home = dirs::home_dir().unwrap_or_default();
        let in_dir = |dir: PathBuf, file: &str| if dir.exists() { vec![dir.join(file)] } else { vec![] };
        match self {
            Client::Cursor => in_dir(home.join(".cursor"), "mcp.json"),
            Client::Windsurf => in_dir(home.join(".codeium").join("windsurf"), "mcp_config.json"),
            Client::Antigravity => in_dir(home.join(".gemini").join("config"), "mcp_config.json"),
            Client::ClaudeDesktop => claude_desktop_dirs().into_iter().map(|d| d.join("claude_desktop_config.json")).collect(),
            Client::ClaudeCode | Client::Codex => vec![],
        }
    }
}

fn claude_desktop_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    #[cfg(windows)]
    {
        let classic = dirs::config_dir().unwrap_or_default().join("Claude");
        let classic_app = dirs::data_local_dir().unwrap_or_default().join("AnthropicClaude");
        if classic.exists() || classic_app.exists() {
            v.push(classic);
        }
        // Microsoft Store build keeps its config inside the package folder.
        if let Ok(rd) = std::fs::read_dir(dirs::data_local_dir().unwrap_or_default().join("Packages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("Claude_") {
                    v.push(e.path().join("LocalCache").join("Roaming").join("Claude"));
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        // macOS: ~/Library/Application Support/Claude, Linux: ~/.config/Claude
        let d = dirs::config_dir().unwrap_or_default().join("Claude");
        if d.exists() {
            v.push(d);
        }
    }
    v
}

// ---------- JSON clients ----------

fn read_json(path: &Path) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(s) => {
            let s = s.trim_start_matches('\u{feff}');
            if s.trim().is_empty() {
                return Ok(json!({}));
            }
            serde_json::from_str(s).with_context(|| format!("{} is not valid JSON; fix or delete it first", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

fn json_status(files: &[PathBuf], exe: &str) -> Result<Status> {
    if files.is_empty() {
        return Ok(Status::Missing);
    }
    let mut best = Status::NotAdded;
    for f in files {
        let v = read_json(f)?;
        match v["mcpServers"][SERVER]["command"].as_str() {
            Some(c) if same_path(c, exe) => return Ok(Status::Added),
            Some(_) => best = Status::Outdated,
            None => {}
        }
    }
    Ok(best)
}

/// Add (`Some(exe)`) or remove (`None`) our server in a `{"mcpServers": {...}}` file.
fn json_write(path: &Path, exe: Option<&str>) -> Result<()> {
    let mut v = read_json(path)?;
    if !v.is_object() {
        bail!("{} has an unexpected format", path.display());
    }
    match exe {
        Some(exe) => {
            if !v["mcpServers"].is_object() {
                v["mcpServers"] = json!({});
            }
            v["mcpServers"][SERVER] = json!({"command": exe, "args": ["--mcp"]});
        }
        None => {
            if let Some(m) = v.get_mut("mcpServers").and_then(|m| m.as_object_mut()) {
                m.remove(SERVER);
            }
        }
    }
    backup(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&v)? + "\n").with_context(|| format!("writing {}", path.display()))
}

fn backup(path: &Path) {
    if path.exists() {
        let mut b = path.as_os_str().to_owned();
        b.push(".bak");
        let _ = std::fs::copy(path, PathBuf::from(b));
    }
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    if cfg!(windows) {
        norm(a) == norm(b)
    } else {
        a == b
    }
}

// ---------- Claude Code (its own CLI) ----------

fn claude(args: &[&str]) -> Result<std::process::Output> {
    // `claude` is often a .cmd shim on Windows, which only `cmd /C` can start.
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let found = crate::local::find_program("claude").ok_or_else(|| anyhow!("could not run claude: it was not found"))?;
        let mut c = Command::new(found);
        c.args(args);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("claude");
        c.args(args);
        c
    };
    cmd.output().map_err(|e| anyhow!("could not run claude: {e}"))
}

pub fn claude_has_burrow(exe: &str) -> bool {
    let cfg = read_json(&dirs::home_dir().unwrap_or_default().join(".claude.json")).unwrap_or(json!({}));
    cfg["mcpServers"][SERVER]["command"].as_str().is_some_and(|c| same_path(c, exe))
}

pub fn antigravity_has_burrow(exe: &str) -> bool {
    matches!(Client::Antigravity.status(exe), Status::Added)
}

pub fn codex_has_burrow(exe: &str) -> bool {
    matches!(codex_status(exe), Ok(Status::Added))
}

fn claude_code_status(exe: &str) -> Result<Status> {
    let installed = claude(&["--version"]).map(|o| o.status.success()).unwrap_or(false);
    if !installed {
        return Ok(Status::Missing);
    }
    // ~/.claude.json holds user-scope servers; reading it is much faster than
    // `claude mcp get`, which starts the server to health-check it.
    let cfg = read_json(&dirs::home_dir().unwrap_or_default().join(".claude.json")).unwrap_or(json!({}));
    Ok(match cfg["mcpServers"][SERVER]["command"].as_str() {
        Some(c) if same_path(c, exe) => Status::Added,
        Some(_) => Status::Outdated,
        None => Status::NotAdded,
    })
}

// ---------- Codex (~/.codex/config.toml) ----------

fn codex_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".codex")
}

const CODEX_HEADER: &str = "[mcp_servers.burrow]";

pub fn codex_mcp_names(text: &str) -> Vec<String> {
    let mut out = vec!["burrow".to_string()];
    for line in text.lines() {
        let t = line.trim();
        let Some(inner) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else { continue };
        let Some(rest) = inner.trim().strip_prefix("mcp_servers.") else { continue };
        let name = if let Some(q) = rest.strip_prefix('"') {
            q.split('"').next().unwrap_or("").to_string()
        } else {
            rest.split('.').next().unwrap_or("").trim().to_string()
        };
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

pub fn codex_config_text() -> String {
    let dir = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(codex_dir);
    std::fs::read_to_string(dir.join("config.toml")).unwrap_or_default()
}

fn codex_status(exe: &str) -> Result<Status> {
    if !codex_dir().exists() {
        return Ok(Status::Missing);
    }
    let text = std::fs::read_to_string(codex_dir().join("config.toml")).unwrap_or_default();
    let Some(block) = toml_block(&text) else { return Ok(Status::NotAdded) };
    let cmd = block.lines().find_map(|l| l.trim().strip_prefix("command").map(|r| r.trim_start_matches([' ', '=']).trim().trim_matches(['"', '\''])));
    Ok(match cmd {
        Some(c) if same_path(&c.replace("\\\\", "\\"), exe) => Status::Added,
        _ => Status::Outdated,
    })
}

/// The `[mcp_servers.burrow]` table (header to the next table), if present.
fn toml_block(text: &str) -> Option<String> {
    let start = text.lines().position(|l| l.trim() == CODEX_HEADER)?;
    let lines: Vec<&str> = text.lines().collect();
    let end = lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map(|i| start + 1 + i).unwrap_or(lines.len());
    Some(lines[start..end].join("\n"))
}

fn codex_write(exe: Option<&str>) -> Result<()> {
    if !codex_dir().exists() {
        bail!("Codex is not installed");
    }
    let path = codex_dir().join("config.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    // drop our existing table, keep everything else as written
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = vec![];
    let mut skipping = false;
    for l in &lines {
        if l.trim() == CODEX_HEADER {
            skipping = true;
            continue;
        }
        if skipping && l.trim_start().starts_with('[') {
            skipping = false;
        }
        if !skipping {
            out.push(l.to_string());
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    if let Some(exe) = exe {
        if !out.is_empty() {
            out.push(String::new());
        }
        let quoted = serde_json::to_string(exe)?; // a JSON string is a valid TOML basic string
        out.push(CODEX_HEADER.into());
        out.push(format!("command = {quoted}"));
        out.push("args = [\"--mcp\"]".into());
    }
    backup(&path);
    std::fs::write(&path, out.join("\n") + "\n").with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_codex_mcp_server() {
        let text = "model = \"x\"\n[mcp_servers.pencil]\ncommand = \"p\"\n[mcp_servers.pencil.env]\nA = \"1\"\n[mcp_servers.\"my tools\"]\ncommand = \"t\"\n[profiles.fast]\n";
        assert_eq!(codex_mcp_names(text), ["burrow", "pencil", "my tools"]);
    }

    #[test]
    fn toml_block_is_found_and_bounded() {
        let t = "model = \"x\"\n\n[mcp_servers.burrow]\ncommand = \"C:\\\\a\\\\burrow.exe\"\nargs = [\"--mcp\"]\n\n[other]\nk = 1\n";
        let b = toml_block(t).unwrap();
        assert!(b.contains("command"));
        assert!(!b.contains("[other]"));
    }

    #[test]
    fn paths_compare_case_insensitively_on_windows() {
        if cfg!(windows) {
            assert!(same_path("C:\\Users\\A\\burrow.exe", "c:/users/a/burrow.exe"));
        }
    }
}
