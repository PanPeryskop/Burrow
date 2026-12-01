use crate::model::{Host, Vault};
use crate::ssh;
use anyhow::{bail, Result};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PREFIX: &str = "burrow-";

pub fn valid_name(name: &str) -> bool {
    name.starts_with(PREFIX) && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn new_name() -> String {
    format!("{PREFIX}{}", &uuid::Uuid::new_v4().simple().to_string()[..6])
}

pub fn start_script(name: Option<&str>) -> String {
    let missing = "printf '\\033[33mtmux is not installed on this server, so this terminal will not survive a disconnect. Install it with: sudo apt install tmux\\033[0m\\r\\n'; exec \"${SHELL:-/bin/sh}\" -l";
    let attach = match name.filter(|n| valid_name(n)) {
        Some(n) => format!("exec tmux new-session -A -s {n} \\; set-option mouse on"),
        None => format!(
            "n=1; while tmux has-session -t \"={PREFIX}$n\" 2>/dev/null && [ \"$(tmux display-message -p -t \"={PREFIX}$n\" '#{{session_attached}}')\" != 0 ]; do n=$((n+1)); done; exec tmux new-session -A -s \"{PREFIX}$n\" \\; set-option mouse on"
        ),
    };
    format!("if command -v tmux >/dev/null 2>&1; then {attach}; else {missing}; fi")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub name: String,
    pub attached: bool,
    pub windows: u32,
    pub created: String,
    pub command: String,
}

pub fn parse_list(text: &str) -> Vec<Kept> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('|');
            let name = p.next()?.trim().to_string();
            if !valid_name(&name) {
                return None;
            }
            let attached = p.next()?.trim() != "0";
            let windows = p.next()?.trim().parse().unwrap_or(1);
            let created = p
                .next()
                .and_then(|t| t.trim().parse::<i64>().ok())
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            let command = p.next().unwrap_or("").trim().to_string();
            Some(Kept { name, attached, windows, created, command })
        })
        .collect()
}

pub async fn list(host: &Host, vault: &Vault) -> Result<Vec<Kept>> {
    let c = ssh::connect(host, vault).await?;
    let r = ssh::exec(&c.handle, "command -v tmux >/dev/null || { echo __none__; exit 0; }; tmux list-sessions -F '#{session_name}|#{session_attached}|#{session_windows}|#{session_created}|#{pane_current_command}' 2>/dev/null; true", Duration::from_secs(20), None).await?;
    if r.stdout.trim() == "__none__" {
        bail!("tmux is not installed on this server");
    }
    Ok(parse_list(&r.stdout))
}

pub async fn end(host: &Host, vault: &Vault, name: &str) -> Result<()> {
    if !valid_name(name) {
        bail!("Burrow only ends its own terminals");
    }
    let c = ssh::connect(host, vault).await?;
    let r = ssh::exec(&c.handle, &format!("tmux kill-session -t ={name}"), Duration::from_secs(20), None).await?;
    if r.exit_code != Some(0) {
        bail!("{}", r.stderr.trim());
    }
    Ok(())
}

#[derive(Default)]
pub struct Manager {
    pub host: Option<Host>,
    pub loading: bool,
    pub result: Option<std::result::Result<Vec<Kept>, String>>,
    pub busy: Option<String>,
}

pub fn refresh(state: &Arc<Mutex<Manager>>, rt: &tokio::runtime::Handle, ctx: &egui::Context, host: Host, vault: Vault) {
    {
        let mut m = state.lock().unwrap();
        m.loading = true;
        m.host = Some(host.clone());
    }
    let (state, ctx) = (state.clone(), ctx.clone());
    rt.spawn(async move {
        let r = list(&host, &vault).await.map_err(|e| e.to_string());
        let mut m = state.lock().unwrap();
        m.loading = false;
        m.result = Some(r);
        ctx.request_repaint();
    });
}

pub fn kill(state: &Arc<Mutex<Manager>>, rt: &tokio::runtime::Handle, ctx: &egui::Context, host: Host, vault: Vault, name: String) {
    state.lock().unwrap().busy = Some(name.clone());
    let (state2, ctx2, rt2) = (state.clone(), ctx.clone(), rt.clone());
    rt.spawn(async move {
        let r = end(&host, &vault, &name).await;
        {
            let mut m = state2.lock().unwrap();
            m.busy = None;
            if let Err(e) = r {
                m.result = Some(Err(e.to_string()));
            }
        }
        refresh(&state2, &rt2, &ctx2, host, vault);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_only_use_safe_names() {
        assert!(start_script(Some("burrow-3")).contains("new-session -A -s burrow-3"));
        assert!(!start_script(Some("burrow-1; rm -rf /")).contains("rm -rf"));
        assert!(start_script(None).contains("session_attached"));
        assert!(start_script(None).contains("command -v tmux"));
        let a = new_name();
        assert!(valid_name(&a) && a != new_name());
        assert!(start_script(Some(&a)).contains(&format!("-s {a}")));
    }

    #[test]
    fn reads_tmux_sessions() {
        let v = parse_list("burrow-1|0|2|1764590000|htop\nwork|1|1|1764590000|bash\nburrow-2|1|1|bad|bash\n");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "burrow-1");
        assert!(!v[0].attached);
        assert_eq!(v[0].windows, 2);
        assert_eq!(v[0].command, "htop");
        assert!(v[1].attached && v[1].created.is_empty());
    }
}
