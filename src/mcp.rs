use crate::deploy::{self, Job};
use crate::model::{self, AppDef, AppKind, ConfirmLevel, ForwardKind, Host, PortForward, Snippet, Vault};
use crate::shared::bridge_call;
use crate::ssh::{self, SftpConn, SshHandle};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Need {
    Read,
    Exec,
    FileWrite,
    VaultEdit,
    App,
    Deploy,
}

struct ToolDef {
    name: &'static str,
    desc: &'static str,
    props: Value,
    required: &'static [&'static str],
    need: Need,
}

fn s(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
fn n(desc: &str) -> Value {
    json!({"type": "integer", "description": desc})
}
fn b(desc: &str) -> Value {
    json!({"type": "boolean", "description": desc})
}
fn obj(desc: &str) -> Value {
    json!({"type": "object", "additionalProperties": {"type": "string"}, "description": desc})
}
fn arr(desc: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": desc})
}

const HOST: &str = "Saved host: its label, address or id (see list_hosts)";
const APP: &str = "App name (see list_apps)";

fn defs() -> Vec<ToolDef> {
    use Need::*;
    let host_fields = |required_address: bool| {
        let mut m = serde_json::Map::new();
        m.insert("address".into(), s(if required_address { "IP or domain name" } else { "New IP or domain name" }));
        m.insert("label".into(), s("Friendly name shown in the app"));
        m.insert("port".into(), n("SSH port (default 22)"));
        m.insert("username".into(), s("Login user (default root)"));
        m.insert("password".into(), s("Password (only stored if the user allowed agents to handle secrets)"));
        m.insert("key".into(), s("Name or id of a key from list_keys to log in with"));
        m.insert("group".into(), s("Group/folder name, e.g. Production"));
        m.insert("tags".into(), arr("Tags"));
        m.insert("notes".into(), s("Free-text notes"));
        m.insert("startup_snippet".into(), s("Snippet name to run when a terminal opens"));
        m.insert("favorite".into(), b("Mark as favorite"));
        Value::Object(m)
    };
    let mut update = host_fields(false);
    update["host"] = s(HOST);
    vec![
        ToolDef { name: "list_hosts", desc: "List saved servers (hosts) with id, label, address, user, group and tags. production=true means a live server where changes usually wait for the user. Passwords are never shown.", props: json!({"query": s("Optional text to filter by name, address, group or tag"), "group": s("Only this group")}), required: &[], need: Read },
        ToolDef { name: "get_host", desc: "Show one saved host's settings.", props: json!({"host": s(HOST)}), required: &["host"], need: Read },
        ToolDef { name: "add_host", desc: "Save a new server in the vault.", props: host_fields(true), required: &["address"], need: VaultEdit },
        ToolDef { name: "update_host", desc: "Change a saved host. Only the fields you pass are changed.", props: update, required: &["host"], need: VaultEdit },
        ToolDef { name: "delete_host", desc: "Remove a saved host (and its tunnels) from the vault.", props: json!({"host": s(HOST)}), required: &["host"], need: VaultEdit },
        ToolDef { name: "list_snippets", desc: "List saved command snippets.", props: json!({}), required: &[], need: Read },
        ToolDef { name: "save_snippet", desc: "Create a snippet, or replace the one with the same name.", props: json!({"name": s("Snippet name"), "command": s("Shell commands"), "description": s("What it does")}), required: &["name", "command"], need: VaultEdit },
        ToolDef { name: "delete_snippet", desc: "Delete a snippet.", props: json!({"snippet": s("Snippet name or id")}), required: &["snippet"], need: VaultEdit },
        ToolDef { name: "list_keys", desc: "List SSH keys in the keychain (public part and fingerprint only).", props: json!({}), required: &[], need: Read },
        ToolDef { name: "generate_key", desc: "Create a new SSH key pair in the keychain.", props: json!({"name": s("Key name"), "type": s("ed25519 (default), rsa or ecdsa")}), required: &["name"], need: VaultEdit },
        ToolDef { name: "get_public_key", desc: "Get the public key text (for authorized_keys, GitHub, etc).", props: json!({"key": s("Key name or id")}), required: &["key"], need: Read },
        ToolDef { name: "install_key_on_host", desc: "Add a keychain key to a server's ~/.ssh/authorized_keys and optionally make the host use it.", props: json!({"key": s("Key name or id"), "host": s(HOST), "use_for_login": b("Also set this key as the host's login key (default true)")}), required: &["key", "host"], need: Exec },
        ToolDef { name: "delete_key", desc: "Delete a key from the keychain.", props: json!({"key": s("Key name or id")}), required: &["key"], need: VaultEdit },
        ToolDef { name: "list_port_forwards", desc: "List saved port-forwarding (tunnel) rules.", props: json!({}), required: &[], need: Read },
        ToolDef { name: "save_port_forward", desc: "Create or replace (by name) a tunnel rule. kind=local forwards one port; kind=dynamic makes a SOCKS5 proxy.", props: json!({"name": s("Rule name"), "host": s(HOST), "kind": s("local (default) or dynamic"), "bind_address": s("Listen address on this computer (default 127.0.0.1)"), "bind_port": n("Listen port on this computer"), "dest_host": s("Destination as seen from the server (local kind)"), "dest_port": n("Destination port (local kind)"), "auto_start": b("Start when the app opens")}), required: &["name", "host", "bind_port"], need: VaultEdit },
        ToolDef { name: "delete_port_forward", desc: "Delete a tunnel rule.", props: json!({"forward": s("Rule name or id")}), required: &["forward"], need: VaultEdit },
        ToolDef { name: "list_known_hosts", desc: "List remembered server identities (fingerprints).", props: json!({}), required: &[], need: Read },
        ToolDef { name: "forget_known_host", desc: "Forget a server identity. The user confirms the new one in Burrow at the next connection.", props: json!({"address": s("Server address"), "port": n("Port (default 22)")}), required: &["address"], need: VaultEdit },
        ToolDef { name: "connection_history", desc: "Recent connections (who, when, terminal/SFTP/agent).", props: json!({"limit": n("How many (default 30)")}), required: &[], need: Read },
        ToolDef { name: "test_connection", desc: "Check that a host is reachable and the login works.", props: json!({"host": s(HOST)}), required: &["host"], need: Read },
        ToolDef { name: "run_command", desc: "Run a shell command on a server and return stdout, stderr and exit code. Non-interactive (no TTY); use app_run_in_terminal for interactive programs.", props: json!({"host": s(HOST), "command": s("Shell command line"), "cwd": s("Folder to run in"), "timeout_secs": n("Give up after this many seconds (default 120)"), "stdin": s("Text to feed to the command's input")}), required: &["host", "command"], need: Exec },
        ToolDef { name: "run_command_on_many", desc: "Run the same command on several servers in parallel.", props: json!({"hosts": arr("Host labels/addresses/ids"), "group": s("Or: every host in this group"), "command": s("Shell command line"), "timeout_secs": n("Per host, default 120")}), required: &["command"], need: Exec },
        ToolDef { name: "run_snippet", desc: "Run a saved snippet on one or more servers. Snippets can have values written as {{name}} or {{name:default}}; pass them in params.", props: json!({"snippet": s("Snippet name or id"), "hosts": arr("Host labels/addresses/ids"), "params": {"type": "object", "description": "Values for the snippet's {{name}} placeholders", "additionalProperties": {"type": "string"}}}), required: &["snippet", "hosts"], need: Exec },
        ToolDef { name: "server_state", desc: "Snapshot of a server (OS, open ports, running services, cron jobs and timers, users, disks, certificates, containers, pm2, package count) and what changed since the previous scan. Reuses the last scan unless refresh=true or it is older than an hour. Read this before exploring a server you don't know.", props: json!({"host": s(HOST), "refresh": b("Scan again now (takes a few seconds)")}), required: &["host"], need: Read },
        ToolDef { name: "list_services", desc: "What runs on a server under pm2, Docker and systemd: name, status, CPU, memory, restarts. Failed ones are marked.", props: json!({"host": s(HOST), "kinds": arr("Any of pm2, docker, systemd (default all)")}), required: &["host"], need: Read },
        ToolDef { name: "service_logs", desc: "Recent log lines of a pm2 process, Docker container or systemd service.", props: json!({"host": s(HOST), "kind": s("pm2, docker or systemd"), "name": s("Process, container or service name from list_services"), "lines": n("How many lines (default 100)")}), required: &["host", "kind", "name"], need: Read },
        ToolDef { name: "server_overview", desc: "Quick health report: OS, uptime/load, CPU, memory, disks, top processes, listening ports.", props: json!({"host": s(HOST)}), required: &["host"], need: Exec },
        ToolDef { name: "list_directory", desc: "List files and folders on a server (SFTP) with size, date and permissions.", props: json!({"host": s(HOST), "path": s("Folder (default: home)"), "show_hidden": b("Include dot-files (default true)")}), required: &["host"], need: Read },
        ToolDef { name: "read_file", desc: "Read a text file from a server.", props: json!({"host": s(HOST), "path": s("File path"), "max_bytes": n("Limit (default 200000)")}), required: &["host", "path"], need: Read },
        ToolDef { name: "write_file", desc: "Create or overwrite (or append to) a file on a server.", props: json!({"host": s(HOST), "path": s("File path"), "content": s("Text to write"), "append": b("Append instead of replace")}), required: &["host", "path", "content"], need: FileWrite },
        ToolDef { name: "upload", desc: "Copy a file or whole folder from this computer to a server.", props: json!({"host": s(HOST), "local_path": s("Path on this computer"), "remote_path": s("Destination path on the server (folder/ or full name)")}), required: &["host", "local_path", "remote_path"], need: FileWrite },
        ToolDef { name: "download", desc: "Copy a file or whole folder from a server to this computer.", props: json!({"host": s(HOST), "remote_path": s("Path on the server"), "local_path": s("Destination on this computer (default: Downloads folder)")}), required: &["host", "remote_path"], need: FileWrite },
        ToolDef { name: "make_directory", desc: "Create a folder (and missing parents) on a server.", props: json!({"host": s(HOST), "path": s("Folder path")}), required: &["host", "path"], need: FileWrite },
        ToolDef { name: "delete_path", desc: "Delete a file or a folder with everything inside on a server.", props: json!({"host": s(HOST), "path": s("Path")}), required: &["host", "path"], need: FileWrite },
        ToolDef { name: "move_path", desc: "Rename or move a file/folder on a server.", props: json!({"host": s(HOST), "from": s("Current path"), "to": s("New path")}), required: &["host", "from", "to"], need: FileWrite },
        ToolDef { name: "copy_path", desc: "Copy a file/folder to another place on the same server.", props: json!({"host": s(HOST), "from": s("Source path"), "to": s("Destination path")}), required: &["host", "from", "to"], need: FileWrite },
        ToolDef { name: "compress", desc: "Pack files/folders on a server into a .zip or .tar.gz.", props: json!({"host": s(HOST), "folder": s("Folder that contains the items"), "items": arr("Names inside that folder"), "archive": s("Archive file name, e.g. backup.zip or backup.tar.gz")}), required: &["host", "folder", "items", "archive"], need: FileWrite },
        ToolDef { name: "extract", desc: "Unpack a .zip/.tar.gz/.tar.xz/.tar.bz2/.gz/.7z/.rar on a server into a new folder next to it, named after the archive. Never replaces files that are already there.", props: json!({"host": s(HOST), "archive": s("Full path of the archive")}), required: &["host", "archive"], need: FileWrite },
        ToolDef { name: "set_permissions", desc: "chmod a file/folder on a server.", props: json!({"host": s(HOST), "path": s("Path"), "mode": s("Octal mode like 755 or 644"), "recursive": b("Apply inside folders too")}), required: &["host", "path", "mode"], need: FileWrite },
        ToolDef { name: "file_info", desc: "Size, type, dates and permissions of a path on a server (folders include total size).", props: json!({"host": s(HOST), "path": s("Path")}), required: &["host", "path"], need: Read },
        ToolDef { name: "search_files", desc: "Find files by name pattern and/or containing text under a folder on a server.", props: json!({"host": s(HOST), "folder": s("Where to search"), "name_pattern": s("Like *.log"), "contains": s("Text the file must contain"), "max_results": n("Default 200")}), required: &["host", "folder"], need: Read },
        ToolDef { name: "app_window_status", desc: "Whether the Burrow window is open, and how many terminals and tunnels it has.", props: json!({}), required: &[], need: Read },
        ToolDef { name: "app_list_terminals", desc: "Terminal tabs open in the app (session ids, host, state).", props: json!({}), required: &[], need: Read },
        ToolDef { name: "app_open_terminal", desc: "Open a visible terminal tab in the app for a host (the user can watch). Returns session_id and the first screen.", props: json!({"host": s(HOST), "command": s("Optional command to type right away")}), required: &["host"], need: App },
        ToolDef { name: "app_send_input", desc: "Type into an open terminal. Use keys for special keys: enter, tab, escape, backspace, up, down, left, right, ctrl-c, ctrl-d, ctrl-z, ctrl-l, ctrl-r, ctrl-x, ctrl-o, q. Returns the screen afterwards.", props: json!({"session_id": n("From app_list_terminals"), "text": s("Text to type"), "keys": arr("Special keys to press after the text"), "enter": b("Press Enter at the end"), "wait_ms": n("How long to wait for output (default 600)")}), required: &["session_id"], need: App },
        ToolDef { name: "app_read_terminal", desc: "Read what an open terminal shows (optionally with scrollback).", props: json!({"session_id": n("Session id"), "scrollback_lines": n("Extra lines above the screen")}), required: &["session_id"], need: Read },
        ToolDef { name: "app_run_in_terminal", desc: "Type a command + Enter into an open terminal and wait until output goes quiet; returns the text. Good for interactive or long-running work the user should see.", props: json!({"session_id": n("Session id"), "command": s("Command line"), "timeout_secs": n("Max wait (default 30)"), "idle_ms": n("Quiet time that counts as finished (default 1200)"), "scrollback_lines": n("Lines of history to include (default 60)")}), required: &["session_id", "command"], need: App },
        ToolDef { name: "app_close_terminal", desc: "Close a terminal tab.", props: json!({"session_id": n("Session id")}), required: &["session_id"], need: App },
        ToolDef { name: "app_list_tunnels", desc: "Running tunnels (port forwards) in the app with status.", props: json!({}), required: &[], need: Read },
        ToolDef { name: "app_start_tunnel", desc: "Start a saved port-forwarding rule in the app.", props: json!({"forward": s("Rule name or id")}), required: &["forward"], need: App },
        ToolDef { name: "app_stop_tunnel", desc: "Stop a running tunnel.", props: json!({"forward": s("Rule name or id")}), required: &["forward"], need: App },
        ToolDef { name: "app_open_file_browser", desc: "Open the SFTP file browser tab for a host so the user can see the files.", props: json!({"host": s(HOST)}), required: &["host"], need: App },
        ToolDef { name: "deploy_app", desc: "Deploy a project folder from this computer to a server and keep it running. Detects Node.js (pm2), Python (pm2 + venv), static sites (Caddy) and Docker/Compose. Each deploy is a new release; if the app doesn't answer on its port it is rolled back automatically. Creates or updates the app by name, so later deploys only need the name. Use plan=true first to see what will happen. Long deploys continue in the background: follow them with job_status.", props: json!({"name": s("App name, e.g. my-api"), "host": s("Saved host to deploy to (needed the first time)"), "local_path": s("Project folder on this computer (needed the first time)"), "port": n("Port the app listens on; it gets $PORT (default 3000)"), "kind": s("auto (default), node, python, static or compose"), "install_command": s("Override, e.g. npm ci"), "build_command": s("Override, e.g. npm run build"), "start_command": s("Override, e.g. node dist/server.js (gets $PORT)"), "before_command": s("Runs on the server in the new release, after the build and before it starts, with the app's variables, e.g. a database migration. If it fails, the old version stays. Empty removes it"), "after_command": s("Runs when the new version answers, e.g. to warm up a cache. Empty removes it"), "domain": s("Optional domain served over HTTPS by Caddy, e.g. api.example.com"), "remote_dir": s("Folder on the server (default ~/apps/<name>)"), "health_path": s("Path checked after deploy, default / (e.g. /healthz)"), "env": obj("Environment variables to set, e.g. {\"DATABASE_URL\": \"...\"}"), "plan": b("Only show the plan and which files would change, change nothing"), "wait_secs": n("How long to wait for the result before returning a job_id (default 120)")}), required: &["name"], need: Deploy },
        ToolDef { name: "job_status", desc: "Progress and log of a background job (deploy, rollback, prepare_server, expose_app).", props: json!({"job_id": s("From the tool that started it"), "lines": n("Log lines to show (default 60)")}), required: &["job_id"], need: Read },
        ToolDef { name: "list_apps", desc: "Apps deployed with Burrow: host, kind, port, domain, current release and last deploy result.", props: json!({}), required: &[], need: Read },
        ToolDef { name: "app_status", desc: "Live status of a deployed app: process state, memory, restarts, whether it answers on its port, releases on the server.", props: json!({"app": s(APP)}), required: &["app"], need: Read },
        ToolDef { name: "app_logs", desc: "Recent output of a deployed app (pm2 or docker logs).", props: json!({"app": s(APP), "lines": n("How many lines (default 100)")}), required: &["app"], need: Read },
        ToolDef { name: "app_restart", desc: "Restart a deployed app.", props: json!({"app": s(APP)}), required: &["app"], need: Deploy },
        ToolDef { name: "app_rollback", desc: "Switch a deployed app back to an earlier release (default: the one before the current).", props: json!({"app": s(APP), "release": s("Release name from app_status (optional)")}), required: &["app"], need: Deploy },
        ToolDef { name: "app_remove", desc: "Stop a deployed app and forget it. Files on the server are kept unless delete_files=true.", props: json!({"app": s(APP), "delete_files": b("Also delete the app folder on the server")}), required: &["app"], need: Deploy },
        ToolDef { name: "set_app_env", desc: "Set or remove environment variables of an app and restart it so they apply. Values are stored in the vault and written to .env (chmod 600) on the server.", props: json!({"app": s(APP), "set": obj("Variables to add or change"), "unset": arr("Variable names to remove")}), required: &["app"], need: Deploy },
        ToolDef { name: "expose_app", desc: "Make an app reachable from outside: serve it on a domain with automatic HTTPS (Caddy) and/or open its port in the ufw firewall.", props: json!({"app": s(APP), "domain": s("Domain whose DNS points at the server, e.g. app.example.com"), "open_port": b("Open the app's port in ufw")}), required: &["app"], need: Deploy },
        ToolDef { name: "prepare_server", desc: "Check or install what deploys need on a Debian/Ubuntu server: node, pm2, caddy, docker. Needs root or passwordless sudo to install.", props: json!({"host": s(HOST), "components": arr("Any of node, pm2, caddy, docker (default node and pm2)"), "check_only": b("Only report what is installed")}), required: &["host"], need: Deploy },
        ToolDef { name: "sync_folder", desc: "Upload a local folder to a server, sending only new or changed files and skipping .git, node_modules, .env and .gitignore entries. Optionally delete remote files that no longer exist locally.", props: json!({"host": s(HOST), "local_path": s("Folder on this computer"), "remote_path": s("Folder on the server, e.g. ~/site"), "delete": b("Delete remote files missing locally (default false)")}), required: &["host", "local_path", "remote_path"], need: FileWrite },
        ToolDef { name: "app_notify", desc: "Show a short message to the user in the app.", props: json!({"message": s("Message")}), required: &["message"], need: App },
    ]
}

pub fn tool_list() -> &'static [(&'static str, &'static str)] {
    static LIST: std::sync::OnceLock<Vec<(&str, &str)>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| defs().into_iter().map(|d| (d.name, d.desc)).collect())
}

fn tools_json() -> Value {
    Value::Array(
        defs()
            .into_iter()
            .map(|d| {
                let read_only = d.need == Need::Read;
                let destructive = matches!(d.name, "delete_host" | "delete_path" | "delete_key" | "delete_snippet" | "delete_port_forward" | "write_file" | "forget_known_host" | "app_remove" | "app_rollback");
                json!({
                    "name": d.name,
                    "description": d.desc,
                    "inputSchema": {"type": "object", "properties": d.props, "required": d.required},
                    "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive, "openWorldHint": d.need != Need::VaultEdit},
                })
            })
            .collect(),
    )
}

fn just_looks(name: &str, a: &Value) -> bool {
    name == "run_command" && a["stdin"].as_str().is_none_or(str::is_empty) && a["command"].as_str().is_some_and(crate::danger::only_looks)
}

fn waits_for_the_user(name: &str, need: Need, a: &Value) -> bool {
    match name {
        "app_send_input" | "app_run_in_terminal" => true,
        "app_open_terminal" => a["command"].as_str().is_some_and(|c| !c.trim().is_empty()),
        _ => !just_looks(name, a) && tracked(name, need, a),
    }
}

pub struct Runner(Mcp);

impl Runner {
    pub fn new() -> Runner {
        Runner(Mcp::new())
    }

    pub async fn run(&mut self, client: &str, name: &str, a: &Value) -> Result<()> {
        let def = defs().into_iter().find(|d| d.name == name).ok_or_else(|| anyhow!("Unknown tool {name}"))?;
        let v = Vault::try_load()?;
        self.0.check(&v, def.need)?;
        self.0.need = def.need;
        self.0.rec.session.client = client.to_string();
        self.0.failed = false;
        let shown = if a["command"].is_string() { a.clone() } else { pinned(&v, name, a)? };
        let r = self.0.perform(def, name, &shown, v).await;
        let r = match r {
            Ok(v) => self.finished(v).await,
            e => e,
        };
        model::agent_log(name, &format!("{} (planned, run by the user){}", summarize(name, a), r.as_ref().err().map(|e| format!(" \u{2192} {e}")).unwrap_or_default()), r.is_ok());
        r.map(|_| ())
    }

    #[cfg(test)]
    pub async fn answer(&mut self, call: &str, name: &str, a: &Value) -> Value {
        self.0.answer(call, name, a).await
    }

    #[cfg(test)]
    pub async fn as_agent(&mut self, name: &str, a: Value) -> Result<Value> {
        self.0.call(name, &a).await
    }

    async fn finished(&mut self, v: Value) -> Result<Value> {
        if let Some(job) = v["job_id"].as_str().and_then(|id| self.0.jobs.get(id).cloned()) {
            while !job.is_done() {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            if let Some(Err(e)) = job.result() {
                bail!("{e}");
            }
        }
        match &v {
            Value::String(text) if self.0.failed => bail!("{}", clip(text.trim(), 600)),
            _ => Ok(v),
        }
    }
}

static CANCELLED: Mutex<Vec<String>> = Mutex::new(vec![]);

pub fn mark_cancelled(call: &str) {
    let mut all = CANCELLED.lock();
    if all.len() > 1000 {
        all.drain(..500);
    }
    all.push(call.into());
}

pub fn is_cancelled(call: &str) -> bool {
    !call.is_empty() && CANCELLED.lock().iter().any(|c| c == call)
}

pub fn cancel(call: &str) {
    mark_cancelled(call);
    let _ = bridge_call("cancel", json!({"call": call}));
}

struct Desk {
    used: std::time::Instant,
    agent: Arc<tokio::sync::Mutex<Mcp>>,
}

static DESKS: Mutex<Option<HashMap<String, Desk>>> = Mutex::new(None);
const DESK_IDLE: Duration = Duration::from_secs(12 * 3600);

pub async fn call_in_window(p: &Value) -> Value {
    let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
    let agent = {
        let mut desks = DESKS.lock();
        let desks = desks.get_or_insert_with(HashMap::new);
        desks.retain(|_, d| d.used.elapsed() < DESK_IDLE || Arc::strong_count(&d.agent) > 1);
        let desk = desks.entry(text("session")).or_insert_with(|| Desk { used: std::time::Instant::now(), agent: Arc::new(tokio::sync::Mutex::new(Mcp::new())) });
        desk.used = std::time::Instant::now();
        desk.agent.clone()
    };
    let mut agent = agent.lock().await;
    agent.rec.session.client = text("client").chars().take(40).collect();
    agent.folder = p["folder"].as_str().map(Into::into);
    ssh::quietly(ssh::for_agent(agent.answer(&text("call"), &text("tool"), &p["args"]))).await
}

pub fn leave_window(session: &str) {
    if let Some(desks) = DESKS.lock().as_mut() {
        desks.remove(session);
    }
}

fn ask_window(session: &str, call: &str, client: &str, tool: &str, args: &Value) -> Value {
    let mut args = args.clone();
    if let Some(p) = args["local_path"].as_str().filter(|p| !p.is_empty() && !p.starts_with('~')).and_then(|p| std::path::absolute(p).ok()) {
        args["local_path"] = json!(p.to_string_lossy());
    }
    let asked = json!({"session": session, "call": call, "client": client, "tool": tool, "args": args, "folder": std::env::current_dir().ok()});
    crate::shared::bridge_call_for("agent_call", asked, Duration::from_secs(LONGEST + 1800)).unwrap_or_else(|e| {
        let text = if bridge_call("locked", json!({})).is_err() { "Burrow is locked. Ask the user to open the Burrow window and type the master password first.".to_string() } else { e.to_string() };
        json!({"content": [{"type": "text", "text": format!("Error: {text}")}], "isError": true})
    })
}

pub fn serve() {
    crate::ssh::agent_process();
    serve_on(std::io::BufReader::new(std::io::stdin()), std::io::stdout());
}

struct Work {
    id: Value,
    call: String,
    tool: String,
    args: Value,
}

pub fn serve_on(input: impl BufRead + Send + 'static, output: impl Write + Send + 'static) {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut m = Mcp::new();
    let session = model::new_id();
    let output = Arc::new(Mutex::new(output));
    let client = Arc::new(Mutex::new(m.rec.session.client.clone()));
    let calls: Arc<Mutex<HashMap<String, String>>> = Default::default();
    let (tx, work) = std::sync::mpsc::channel::<Work>();
    {
        let (output, client, calls) = (output.clone(), client.clone(), calls.clone());
        std::thread::spawn(move || {
            for line in input.lines().map_while(std::result::Result::ok).filter(|l| !l.trim().is_empty()) {
                if let Some(reply) = take_line(&line, &client, &calls, &tx) {
                    say(&output, &reply);
                }
            }
        });
    }
    for w in work {
        if !is_cancelled(&w.call) {
            let name = client.lock().clone();
            let r = if crate::vault_key::has_master_password() {
                ask_window(&session, &w.call, &name, &w.tool, &w.args)
            } else {
                m.rec.session.client = name;
                rt.block_on(ssh::for_agent(m.answer(&w.call, &w.tool, &w.args)))
            };
            if !is_cancelled(&w.call) {
                say(&output, &json!({"jsonrpc": "2.0", "id": w.id, "result": r}));
            }
        }
        calls.lock().remove(&w.id.to_string());
    }
    let _ = bridge_call("agent_left", json!({"session": session}));
}

fn say(output: &Mutex<impl Write>, reply: &Value) {
    let mut o = output.lock();
    let _ = writeln!(o, "{reply}");
    let _ = o.flush();
}

fn take_line(line: &str, client: &Mutex<String>, calls: &Mutex<HashMap<String, String>>, work: &std::sync::mpsc::Sender<Work>) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
    };
    let id = req.get("id").cloned();
    let params = &req["params"];
    let helper = std::env::var_os("BURROW_AI_HELPER").is_some();
    let result = match req["method"].as_str().unwrap_or("") {
        "initialize" => {
            if let Some(c) = params["clientInfo"]["title"].as_str().or(params["clientInfo"]["name"].as_str()).filter(|c| !c.trim().is_empty()) {
                *client.lock() = pretty_client(c);
            }
            json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "burrow", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Burrow manages SSH servers saved by the user. Start with list_hosts. Use run_command for one-off commands, the file tools for SFTP, and app_* tools to work in visible terminal tabs while the Burrow window is open. Respect permission errors: the user controls them in the app under Agents > Access."
            })
        }
        "notifications/cancelled" => {
            let call = calls.lock().get(&params["requestId"].to_string()).cloned();
            if let Some(call) = call {
                cancel(&call);
            }
            return None;
        }
        "tools/call" if helper => json!({"content": [{"type": "text", "text": "Burrow's tools are switched off for the terminal AI helper."}], "isError": true}),
        "tools/call" => {
            let id = id?;
            let call = model::new_id();
            calls.lock().insert(id.to_string(), call.clone());
            let args = params.get("arguments").filter(|a| a.is_object()).cloned().unwrap_or(json!({}));
            let _ = work.send(Work { id, call, tool: params["name"].as_str().unwrap_or("").into(), args });
            return None;
        }
        "tools/list" => json!({"tools": if helper { json!([]) } else { tools_json() }}),
        "ping" => json!({}),
        "resources/list" => json!({"resources": []}),
        "prompts/list" => json!({"prompts": []}),
        method => return id.filter(|_| !method.starts_with("notifications/")).map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {method}")}})),
    };
    id.map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

const LONGEST: u64 = 3600;

fn seconds(a: &Value) -> u64 {
    a["timeout_secs"].as_u64().unwrap_or(120).clamp(1, LONGEST)
}

fn secrets_in(name: &str, a: &Value) -> Vec<String> {
    let given = |keys: &[&str], secret: fn(&str) -> bool| -> Vec<String> { keys.iter().filter_map(|k| a[*k].as_str()).filter(|p| secret(p)).map(String::from).collect() };
    let mut out = match name {
        "read_file" => given(&["path"], model::remote_private),
        "download" => given(&["remote_path"], model::holds_secrets),
        "copy_path" | "move_path" => given(&["from"], model::holds_secrets),
        "compress" => packed(a).into_iter().filter(|p| model::holds_secrets(p)).collect(),
        "search_files" if !a["contains"].as_str().unwrap_or("").is_empty() => given(&["folder", "name_pattern"], model::remote_private),
        _ => commands_in(name, a).iter().flat_map(|c| c.split(|c: char| c.is_whitespace() || "\"'`;|&<>()=:,{}".contains(c)).filter(|w| model::remote_private(w)).map(String::from).collect::<Vec<_>>()).collect(),
    };
    out.sort();
    out.dedup();
    out
}

fn packed(a: &Value) -> Vec<String> {
    let folder = a["folder"].as_str().unwrap_or("");
    str_list(a, "items").into_iter().map(|i| if i.starts_with(['/', '~']) { i } else { ssh::join_remote(folder, &i) }).collect()
}

fn pinned(v: &Vault, name: &str, a: &Value) -> Result<Value> {
    let mut a = a.clone();
    if name == "run_snippet" {
        let sn = v.find_snippet(arg(&a, "snippet")?).ok_or_else(|| anyhow!("No such snippet"))?;
        a["command"] = json!(snippet_command(sn, &a)?);
    }
    Ok(a)
}

fn search_cmd(folder: &str, name: &str, text: &str, most: u64) -> String {
    let q = ssh::shell_quote;
    let mut cmd = format!("find {} ", ssh::operand(folder));
    if !name.is_empty() {
        cmd.push_str(&format!("-name {} ", q(name)));
    }
    cmd.push_str("-type f ");
    if !text.is_empty() {
        cmd.push_str(&format!("-exec grep -l -I -F -- {} {{}} + ", q(text)));
    }
    cmd.push_str(&format!("2>/dev/null | head -n {most}"));
    cmd
}

fn pretty_client(c: &str) -> String {
    let low = c.to_lowercase();
    if low.contains("claude-code") || low.contains("claude code") {
        "Claude Code".into()
    } else if low.contains("claude") {
        "Claude".into()
    } else if low.contains("codex") {
        "Codex".into()
    } else if low.contains("cursor") {
        "Cursor".into()
    } else if low.contains("windsurf") {
        "Windsurf".into()
    } else if low.contains("antigravity") || low == "agy" {
        "Antigravity".into()
    } else {
        c.trim().chars().take(40).collect()
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… [cut: {} more bytes]", &s[..end], s.len() - end)
}

fn summarize(name: &str, a: &Value) -> String {
    let mut parts = vec![];
    for k in ["app", "host", "hosts", "command", "path", "from", "to", "remote_path", "local_path", "name", "snippet", "forward", "session_id", "text", "domain", "job_id"] {
        if let Some(v) = a.get(k) {
            let t = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            parts.push(format!("{k}={}", t.chars().take(80).collect::<String>()));
        }
    }
    if parts.is_empty() {
        name.to_string()
    } else {
        parts.join(" ")
    }
}

fn arg<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    a[k].as_str().filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("“{k}” is required"))
}

fn opt(a: &Value, k: &str) -> Option<String> {
    a[k].as_str().map(|s| s.to_string())
}

fn host_json(h: &Host, v: &Vault) -> Value {
    json!({
        "id": h.id, "label": h.display_name(), "address": h.address, "port": h.port,
        "username": if h.username.is_empty() { "root" } else { &h.username },
        "group": h.group, "tags": h.tags, "notes": h.notes, "favorite": h.favorite,
        "has_password": !h.password.is_empty(),
        "key": v.keys.iter().find(|k| k.id == h.key_id).map(|k| k.name.clone()),
        "agent_access": h.agent_access, "agent_read_only": h.agent_read_only, "production": h.production, "last_connected": h.last_connected,
        "startup_snippet": h.startup_snippet,
    })
}

fn exec_text(r: &ssh::ExecResult) -> String {
    let mut out = format!("exit code: {}\n", r.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into()));
    if r.timed_out {
        out.push_str("(stopped waiting: timeout reached)\n");
    }
    if !r.stdout.is_empty() {
        out.push_str("--- stdout ---\n");
        out.push_str(&r.stdout);
        if !r.stdout.ends_with('\n') {
            out.push('\n');
        }
    }
    if !r.stderr.is_empty() {
        out.push_str("--- stderr ---\n");
        out.push_str(&r.stderr);
    }
    out
}

struct Mcp {
    call: String,
    folder: Option<std::path::PathBuf>,
    failed: bool,
    conns: HashMap<String, Arc<SshHandle>>,
    sftps: HashMap<String, Arc<SftpConn>>,
    jobs: HashMap<String, Arc<Job>>,
    need: Need,
    rec: crate::undo::Recorder,
    repeat: HashMap<String, std::time::Instant>,
}

fn port_of(a: &Value, k: &str) -> Result<Option<u16>> {
    match &a[k] {
        Value::Null => Ok(None),
        v => v.as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0).map(Some).ok_or_else(|| anyhow!("{k} must be a number from 1 to 65535")),
    }
}

fn touches_production(name: &str, need: Need, a: &Value) -> bool {
    match name {
        "server_overview" | "download" | "app_notify" | "app_close_terminal" | "app_start_tunnel" | "app_stop_tunnel" | "app_open_file_browser" => false,
        "app_open_terminal" => a["command"].as_str().is_some_and(|c| !c.is_empty()),
        _ => !just_looks(name, a) && (need != Need::Read && tracked(name, need, a) || matches!(name, "app_send_input" | "app_run_in_terminal")),
    }
}

fn asks_on_production(level: ConfirmLevel, name: &str, need: Need, a: &Value) -> bool {
    match level {
        ConfirmLevel::Off => false,
        ConfirmLevel::Risky => is_risky(name, a),
        ConfirmLevel::Changes => touches_production(name, need, a),
    }
}

fn production_reason(v: &Vault, h: &Host) -> String {
    let name = h.display_name();
    if v.host_by_id(&h.id).is_some_and(|own| own.production) {
        return format!("Burrow asks because {name} is marked as production.");
    }
    let other = v.hosts.iter().find(|o| o.id != h.id && o.production && model::same_address(o, h)).cloned().or_else(|| twins(v, h, None).into_iter().find(|t| t.production));
    format!("Burrow asks because {name} is the same server as {}, which is marked as production.", other.map(|o| o.display_name()).unwrap_or_else(|| "another entry".into()))
}

fn never_repeats(name: &str) -> bool {
    name.starts_with("delete_") || matches!(name, "app_remove" | "forget_known_host" | "update_host")
}

const ENTER_KEYS: [&str; 4] = ["enter", "ctrl-j", "ctrl-m", "ctrl-o"];
const RECALL_KEYS: [&str; 9] = ["up", "down", "tab", "ctrl-r", "ctrl-n", "ctrl-p", "ctrl-s", "ctrl-x", "ctrl-y"];

fn presses(a: &Value, keys: &[&str]) -> bool {
    a["keys"].as_array().is_some_and(|k| k.iter().filter_map(Value::as_str).any(|k| keys.contains(&k.to_lowercase().as_str())))
}

fn runs_line(a: &Value) -> bool {
    a["enter"].as_bool() == Some(true) || presses(a, &ENTER_KEYS) || a["text"].as_str().is_some_and(|t| t.contains(['\n', '\r', '\u{0f}']))
}

fn runs_unseen_line(a: &Value) -> bool {
    let unseen = |c: char| c.is_control() && !matches!(c, '\n' | '\r');
    runs_line(a) && (presses(a, &RECALL_KEYS) || a["text"].as_str().is_some_and(|t| t.contains(unseen)))
}

fn in_folder(folder: &str, command: &str) -> String {
    format!("cd -- {} || exit 1\n{command}", ssh::shell_quote(folder))
}

fn is_risky(name: &str, a: &Value) -> bool {
    let flag = |k: &str| a[k].as_bool().unwrap_or(false);
    match name {
        "delete_host" | "delete_path" | "delete_key" | "delete_snippet" | "delete_port_forward" | "forget_known_host" | "update_host" | "install_key_on_host" | "run_command_on_many" | "move_path" | "set_permissions" | "app_remove" | "app_rollback" | "expose_app" | "set_app_env" | "add_host" | "save_snippet" | "save_port_forward" | "write_file" | "upload" | "copy_path" | "extract" => true,
        "deploy_app" => !flag("plan"),
        "prepare_server" => !flag("check_only"),
        "sync_folder" => flag("delete"),
        "run_snippet" => a["hosts"].as_array().is_some_and(|h| h.len() > 1) || !danger_reasons(name, a).is_empty(),
        "run_command" | "app_run_in_terminal" | "app_send_input" | "app_open_terminal" => !danger_reasons(name, a).is_empty(),
        _ => false,
    }
}

fn needs_confirm(level: ConfirmLevel, need: Need, name: &str, a: &Value) -> bool {
    match level {
        ConfirmLevel::Off => false,
        ConfirmLevel::Risky => is_risky(name, a),
        ConfirmLevel::Changes => {
            need != Need::Read && name != "app_notify" && !just_looks(name, a) && !(name == "deploy_app" && a["plan"].as_bool() == Some(true)) && !(name == "prepare_server" && a["check_only"].as_bool() == Some(true))
        }
    }
}

fn visible(text: &str) -> String {
    let hidden = |c: char| (c.is_control() && c != '\n' && c != '\t') || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    text.replace("\r\n", "\n").chars().map(|c| if hidden(c) { format!("<{:02X}>", c as u32) } else { c.to_string() }).collect()
}

fn approval_details(a: &Value) -> String {
    let mut out = vec![];
    for (k, v) in a.as_object().into_iter().flatten() {
        let text = match (k.as_str(), v) {
            ("password", _) => "(hidden)".to_string(),
            ("env" | "set", Value::Object(o)) => o.keys().map(|k| format!("{k} = (hidden)")).collect::<Vec<_>>().join("\n"),
            (_, Value::String(s)) => visible(s),
            (_, other) => visible(&other.to_string()),
        };
        let lines = text.lines().count();
        if lines > 1 {
            out.push(format!("{k} ({lines} lines, {} characters):\n{text}", text.chars().count()));
        } else {
            out.push(format!("{k}: {text}"));
        }
    }
    out.join("\n")
}

fn commands_in(name: &str, a: &Value) -> Vec<String> {
    let mut v = vec![];
    match name {
        "run_command" | "run_command_on_many" | "app_run_in_terminal" | "app_open_terminal" => {
            v.extend(a["command"].as_str().map(String::from));
            v.extend(a["stdin"].as_str().map(String::from));
        }
        "app_send_input" => v.push(format!("{}{}", a["typed_before"].as_str().unwrap_or(""), a["text"].as_str().unwrap_or(""))),
        "run_snippet" => {
            v.extend(a["command"].as_str().map(String::from));
        }
        _ => {}
    }
    v
}

fn snippet_command(sn: &crate::model::Snippet, a: &Value) -> Result<String> {
    let mut values = vec![];
    let mut missing = vec![];
    for (name, default) in crate::model::snippet_params(&sn.command) {
        match a["params"][&name].as_str() {
            Some(v) => values.push((name, v.to_string())),
            None if !default.is_empty() => values.push((name, default)),
            None => missing.push(name),
        }
    }
    if !missing.is_empty() {
        bail!("This snippet needs values for: {}. Pass them in params.", missing.join(", "));
    }
    Ok(sn.for_exec(&crate::model::fill_snippet(&sn.command, &values)))
}

fn danger_reasons(name: &str, a: &Value) -> Vec<&'static str> {
    let mut out = vec![];
    if name == "app_send_input" && runs_unseen_line(a) {
        out.push("Runs a line that Burrow can't read before it starts");
    }
    for c in commands_in(name, a) {
        for r in crate::danger::check(&c) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

struct Asking {
    warning: String,
    why: String,
    hosts: String,
    production: bool,
    repeat: bool,
}

fn ask_user(call: &str, name: &str, a: &Value, ask: &Asking) -> Result<bool> {
    let details = json!({"call": call, "tool": name, "summary": visible(&summarize(name, a)), "details": approval_details(a), "warning": ask.warning, "why": ask.why, "hosts": ask.hosts, "production": ask.production, "repeat": ask.repeat});
    let r = tokio::task::block_in_place(|| bridge_call("approve", details))
        .map_err(|_| anyhow!("The user wants to approve this action in Burrow, but the Burrow window is not open. Ask them to open it and try again."))?;
    if r["late"].as_bool() == Some(true) {
        bail!("{}", crate::shared::late_text(r["locked"].as_bool() == Some(true)));
    }
    if r["approved"].as_bool() != Some(true) {
        bail!("The user declined this action in Burrow.");
    }
    Ok(r["repeat"].as_bool() == Some(true))
}

fn limited(v: &Vault, h: &Host) -> Host {
    model::agent_view(v, h)
}

fn twins(v: &Vault, h: &Host, fingerprint: Option<&str>) -> Vec<Host> {
    let own = |k: &&model::KnownHost| k.port == h.port && k.host.eq_ignore_ascii_case(h.address.trim());
    let mut prints: Vec<&str> = v.known_hosts.iter().filter(own).map(|k| k.fingerprint.as_str()).collect();
    prints.extend(fingerprint);
    let same: Vec<&model::KnownHost> = v.known_hosts.iter().filter(|k| !k.fingerprint.is_empty() && prints.contains(&k.fingerprint.as_str())).collect();
    v.hosts.iter().filter(|x| x.id != h.id && same.iter().any(|k| k.port == x.port && k.host.eq_ignore_ascii_case(x.address.trim()))).map(|x| limited(v, x)).collect()
}

fn keeps_limits(v: &Vault, h: &Host) -> Result<()> {
    if v.settings.agent.per_server && (h.agent_read_only || h.agent_confirm.is_some()) {
        bail!("The user set special limits for agents on “{}”, so only the user can change or delete this entry.", h.display_name());
    }
    Ok(())
}

fn level_for(v: &Vault, hosts: &[Host]) -> ConfirmLevel {
    hosts.iter().map(|h| model::confirm_level(v, h)).max().unwrap_or(v.settings.agent.confirm)
}

impl Mcp {
    fn new() -> Mcp {
        Mcp { call: String::new(), folder: std::env::current_dir().ok(), conns: HashMap::new(), sftps: HashMap::new(), jobs: HashMap::new(), need: Need::Read, rec: crate::undo::Recorder::new(), repeat: HashMap::new(), failed: false }
    }

    fn check(&self, v: &Vault, need: Need) -> Result<()> {
        let a = &v.settings.agent;
        if !a.enabled {
            bail!("The user has turned AI agent access off in Burrow (Agents > Access).");
        }
        let (ok, what) = match need {
            Need::Read => (true, ""),
            Need::Exec => (a.allow_exec, "running commands on servers"),
            Need::FileWrite => (a.allow_file_write, "changing files on servers"),
            Need::VaultEdit => (a.allow_vault_edit, "changing the vault"),
            Need::App => (a.allow_app_control, "controlling terminals in the app"),
            Need::Deploy => (a.allow_deploy, "deploying and managing apps"),
        };
        if !ok {
            bail!("Not allowed: the user has disabled {what} for agents (Burrow → AI Agents).");
        }
        Ok(())
    }

    fn host(&self, v: &Vault, r: &str) -> Result<Host> {
        let h = v.find_host(r).cloned().ok_or_else(|| {
            let names: Vec<String> = v.hosts.iter().map(|h| h.display_name()).collect();
            anyhow!("No saved host matches “{r}”. Saved hosts: {}", if names.is_empty() { "none".into() } else { names.join(", ") })
        })?;
        self.may_use(&h, &limited(v, &h))?;
        for t in twins(v, &h, None) {
            self.may_use(&h, &t)?;
        }
        Ok(h)
    }

    fn may_use(&self, h: &Host, limits: &Host) -> Result<()> {
        if !limits.agent_access {
            bail!("Agents may not use “{}”. The user can allow it in Burrow under Agents > Access.", h.display_name());
        }
        if limits.agent_read_only && self.need != Need::Read {
            bail!("The user lets agents only look at “{}” (read only): listing and reading files work, changes and commands don't.", h.display_name());
        }
        Ok(())
    }

    fn may_edit_rule(&self, v: &Vault, f: &PortForward) -> Result<()> {
        match v.host_by_id(&f.host_id) {
            Some(h) => self.host(v, &h.id).map(|_| ()),
            None => Ok(()),
        }
    }

    fn targets(&self, v: &Vault, name: &str, a: &Value) -> Vec<Host> {
        let mut refs = str_list(a, "hosts");
        refs.extend(opt(a, "host"));
        if let Some(app) = a["app"].as_str().or(if name == "deploy_app" { a["name"].as_str() } else { None }).and_then(|r| v.find_app(r)) {
            refs.push(app.host_id.clone());
        }
        if let Some(g) = opt(a, "group").filter(|_| name == "run_command_on_many") {
            refs.extend(v.hosts.iter().filter(|h| h.group.eq_ignore_ascii_case(&g)).map(|h| h.id.clone()));
        }
        if let Some(id) = a["session_id"].as_u64() {
            let list = tokio::task::block_in_place(|| bridge_call("list_sessions", json!({}))).unwrap_or_default();
            refs.extend(list.as_array().into_iter().flatten().filter(|s| s["session_id"].as_u64() == Some(id)).filter_map(|s| s["host_id"].as_str().map(String::from)));
        }
        let mut out: Vec<Host> = vec![];
        for h in refs.iter().filter_map(|r| v.find_host(r)) {
            if !out.iter().any(|x| x.id == h.id) {
                let mut l = limited(v, h);
                l.production |= twins(v, h, None).iter().any(|t| t.production);
                out.push(l);
            }
        }
        out
    }

    fn local_warning(&self, v: &Vault, name: &str, a: &Value) -> Result<Option<String>> {
        if !matches!(name, "upload" | "sync_folder" | "download" | "deploy_app") {
            return Ok(None);
        }
        let given = opt(a, "local_path").filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
        let usual = || match name {
            "deploy_app" => a["name"].as_str().and_then(|n| v.find_app(n)).map(|app| app.local_path.clone()).filter(|p| !p.is_empty()).map(std::path::PathBuf::from),
            "download" => Some(model::agent_downloads()),
            _ => None,
        };
        let chosen = given.is_some();
        let Some(path) = given.or_else(usual) else { return Ok(None) };
        match model::agent_local_access(v, &path, self.folder.as_deref(), dirs::home_dir().as_deref()) {
            model::LocalAccess::Never(why) if !chosen => Ok(Some(why)),
            model::LocalAccess::Allowed => Ok(None),
            model::LocalAccess::Ask(why) => Ok(Some(why)),
            model::LocalAccess::Never(why) => bail!("{why}"),
        }
    }

    fn confirm(&mut self, v: &Vault, need: Need, name: &str, a: &Value) -> Result<bool> {
        let outside = self.local_warning(v, name, a)?;
        let secrets = if v.settings.agent.asks_about_secret_files() { secrets_in(name, a) } else { vec![] };
        let mut seen = a.clone();
        if name == "app_send_input" && runs_line(a) {
            let line = tokio::task::block_in_place(|| bridge_call("read_terminal", json!({"session_id": a["session_id"]}))).ok().and_then(|r| r["input_line"].as_str().map(crate::danger::strip_prompt));
            seen["typed_before"] = json!(line.unwrap_or_default());
        }
        let hosts = self.targets(v, name, a);
        let live = hosts.iter().find(|h| h.production).filter(|_| asks_on_production(v.settings.agent.on_production, name, need, &seen));
        let level = level_for(v, &hosts);
        let by_level = needs_confirm(level, need, name, &seen);
        let mut reasons: Vec<String> = danger_reasons(name, &seen).into_iter().map(String::from).collect();
        let folder = a["cwd"].as_str().filter(|_| !secrets.is_empty()).unwrap_or("");
        let key = format!("{name}|{}|{folder}|{}", hosts.iter().map(|h| h.id.as_str()).collect::<Vec<_>>().join(","), secrets.join("|"));
        let repeat = reasons.is_empty() && outside.is_none() && !never_repeats(name) && !hosts.is_empty();
        self.repeat.retain(|_, until| *until > std::time::Instant::now());
        let wanted = by_level || live.is_some() || outside.is_some() || !secrets.is_empty();
        if !wanted || (repeat && self.repeat.contains_key(&key)) {
            return Ok(false);
        }
        reasons.extend(outside);
        if !secrets.is_empty() {
            reasons.push(format!("Uses {}, which can hold passwords or keys", secrets.join(", ")));
        }
        let why = match live {
            Some(h) => production_reason(v, h),
            None if by_level => format!("Burrow asks because of your setting: {}.", level.label()),
            None => String::new(),
        };
        let production = live.is_some();
        let ask = Asking { warning: reasons.join(" · "), why, hosts: hosts.iter().map(|h| h.display_name()).collect::<Vec<_>>().join(", "), production, repeat };
        let answer = ask_user(&self.call, name, a, &ask);
        self.still_wanted()?;
        if answer? && repeat {
            self.repeat.insert(key, std::time::Instant::now() + Duration::from_secs(crate::shared::REPEAT_MINUTES * 60));
        }
        Ok(true)
    }

    fn still_wanted(&self) -> Result<()> {
        if is_cancelled(&self.call) {
            bail!("The agent cancelled this call, so nothing was done.");
        }
        Ok(())
    }

    fn no_hidden_secret(&self, v: &Vault, asked: &str, real: &str) -> Result<()> {
        if v.settings.agent.asks_about_secret_files() && !real.is_empty() && model::holds_secrets(real) && !model::holds_secrets(asked) {
            bail!("{asked} leads to {real}, which can hold passwords or keys. Ask for {real} directly, then the user can decide.");
        }
        Ok(())
    }

    async fn no_hidden_secrets(&mut self, v: &Vault, host: &Host, asked: &[String]) -> Result<()> {
        if !v.settings.agent.asks_about_secret_files() {
            return Ok(());
        }
        let Ok(c) = self.sftp(host, v).await else { return Ok(()) };
        for path in asked {
            let real = c.sftp.canonicalize(path.clone()).await.unwrap_or_default();
            self.no_hidden_secret(v, path, &real)?;
        }
        Ok(())
    }

    fn remember(&self, host: &Host, known: Option<model::KnownHost>, kind: &str) {
        let _ = Vault::change(|v| {
            if let Some(k) = known {
                if !v.known_hosts.iter().any(|x| x.host == k.host && x.port == k.port) {
                    v.known_hosts.push(k);
                }
            }
            v.record_history(host, kind, true);
            Ok(())
        });
    }

    fn refuse_twin(&self, v: &Vault, host: &Host, known: &Option<model::KnownHost>) -> Result<()> {
        for t in twins(v, host, known.as_ref().map(|k| k.fingerprint.as_str())) {
            self.may_use(&t, &t).map_err(|e| anyhow!("{e} “{}” is the same server: it has the same identity key.", host.display_name()))?;
        }
        Ok(())
    }

    async fn ssh(&mut self, host: &Host, v: &Vault) -> Result<Arc<SshHandle>> {
        let key = ssh::login_key(host);
        if let Some(h) = self.conns.get(&key) {
            if !h.is_closed() {
                return Ok(h.clone());
            }
        }
        let c = ssh::connect(host, v).await?;
        self.keep(host, v, c)
    }

    async fn ssh_many(&mut self, hosts: &[Host], v: &Vault) -> Vec<Result<Arc<SshHandle>>> {
        let open: Vec<_> = hosts.iter().map(|h| self.conns.get(&ssh::login_key(h)).filter(|c| !c.is_closed()).cloned()).collect();
        let made = futures::future::join_all(hosts.iter().zip(&open).map(|(h, o)| async move { if o.is_some() { None } else { Some(ssh::connect(h, v).await) } })).await;
        hosts
            .iter()
            .zip(open)
            .zip(made)
            .map(|((h, open), made)| match (open, made) {
                (Some(c), _) => Ok(c),
                (None, Some(c)) => self.keep(h, v, c?),
                (None, None) => bail!("not connected"),
            })
            .collect()
    }

    fn keep(&mut self, host: &Host, v: &Vault, c: ssh::Conn) -> Result<Arc<SshHandle>> {
        self.refuse_twin(v, host, &c.new_known)?;
        self.remember(host, c.new_known, "Agent command");
        let h = Arc::new(c.handle);
        self.conns.insert(ssh::login_key(host), h.clone());
        Ok(h)
    }

    async fn sftp(&mut self, host: &Host, v: &Vault) -> Result<Arc<SftpConn>> {
        let key = ssh::login_key(host);
        if let Some(c) = self.sftps.get(&key) {
            if !c.handle.is_closed() {
                return Ok(c.clone());
            }
        }
        let (c, known) = ssh::open_sftp(host, v).await?;
        self.refuse_twin(v, host, &known)?;
        self.remember(host, known, "Agent files");
        let c = Arc::new(c);
        self.sftps.insert(key, c.clone());
        Ok(c)
    }

    async fn sh(&mut self, host: &Host, v: &Vault, cmd: &str, secs: u64) -> Result<ssh::ExecResult> {
        let h = self.ssh(host, v).await?;
        ssh::exec(&h, cmd, Duration::from_secs(secs), None).await
    }

    async fn sh_ok(&mut self, host: &Host, v: &Vault, cmd: &str) -> Result<String> {
        let r = self.sh(host, v, cmd, 600).await?;
        if r.exit_code != Some(0) {
            bail!("{}", if r.stderr.trim().is_empty() { r.stdout.trim().to_string() } else { r.stderr.trim().to_string() });
        }
        Ok(r.stdout)
    }

    async fn answer(&mut self, call: &str, name: &str, args: &Value) -> Value {
        self.call = call.into();
        let summary = summarize(name, args);
        match self.call(name, args).await {
            Ok(v) => {
                model::agent_log(name, &summary, true);
                let text = match v {
                    Value::String(s) => s,
                    other => serde_json::to_string_pretty(&other).unwrap_or_default(),
                };
                json!({"content": [{"type": "text", "text": clip(&text, 120_000)}], "isError": false})
            }
            Err(e) => {
                model::agent_log(name, &format!("{summary} \u{2192} {e}"), false);
                json!({"content": [{"type": "text", "text": format!("Error: {e}")}], "isError": true})
            }
        }
    }

    async fn call(&mut self, name: &str, a: &Value) -> Result<Value> {
        let def = defs().into_iter().find(|d| d.name == name).ok_or_else(|| anyhow!("Unknown tool {name}"))?;
        if crate::vault_key::has_master_password() {
            tokio::task::block_in_place(crate::shared::refuse_when_locked)?;
        }
        let mut v = Vault::try_load()?;
        self.check(&v, def.need)?;
        self.need = def.need;
        let a = &pinned(&v, name, a)?;
        if v.settings.agent.dry_run && waits_for_the_user(name, def.need, a) {
            return self.plan(&v, name, a);
        }
        if self.confirm(&v, def.need, name, a)? {
            v = Vault::try_load()?;
            self.check(&v, def.need)?;
        }
        self.still_wanted()?;
        self.perform(def, name, a, v).await
    }

    fn plan(&mut self, v: &Vault, name: &str, a: &Value) -> Result<Value> {
        let mut refs = str_list(a, "hosts");
        refs.extend(opt(a, "host").filter(|h| !h.is_empty()));
        for r in &refs {
            self.host(v, r)?;
        }
        if let Some(r) = a["app"].as_str() {
            v.find_app(r).ok_or_else(|| anyhow!("No saved app matches \"{r}\""))?;
        }
        let hosts = self.targets(v, name, a);
        let mut reasons: Vec<String> = danger_reasons(name, a).into_iter().map(String::from).collect();
        reasons.extend(self.local_warning(v, name, a)?);
        let waiting = crate::planned::list();
        if waiting.len() >= crate::planned::MOST {
            bail!("{} planned changes are waiting for the user already. Ask them to open Agents > Changes in Burrow first.", waiting.len());
        }
        let item = crate::planned::Item {
            id: crate::planned::new_id(),
            at: model::now(),
            client: self.rec.session.client.clone(),
            tool: name.into(),
            args: a.clone(),
            summary: visible(&summarize(name, a)),
            details: approval_details(a),
            hosts: hosts.iter().map(|h| h.display_name()).collect::<Vec<_>>().join(", "),
            warning: reasons.join(" · "),
            production: hosts.iter().any(|h| h.production),
            error: String::new(),
        };
        crate::planned::save(&item)?;
        if waiting.is_empty() {
            let _ = tokio::task::block_in_place(|| bridge_call("notify", json!({"message": format!("{} planned a change. It waits under Agents > Changes.", item.client)})));
        }
        Ok(json!({
            "planned": true,
            "done": false,
            "would": item.summary,
            "note": "Planning mode: NOTHING was changed or run. This step is on the user's list in Burrow (Agents > Changes) and only the user can run it. Go on planning the next steps as if it worked, then tell the user the list is ready."
        }))
    }

    async fn perform(&mut self, def: ToolDef, name: &str, a: &Value, v: Vault) -> Result<Value> {
        if !tracked(name, def.need, a) {
            return self.dispatch(name, a, v).await;
        }
        let before = v.clone();
        let mut change = crate::undo::Change { id: model::new_id(), at: model::now(), tool: name.into(), summary: summarize(name, a), ..Default::default() };
        self.capture(&mut change, name, a, &v).await;
        let r = self.dispatch(name, a, v).await;
        self.note_created(&mut change).await;
        let after = Vault::load();
        if !after.broken {
            let target_app = a["app"].as_str().or(a["name"].as_str()).map(|t| t.trim().to_lowercase());
            change.vault = crate::undo::vault_diff(&before, &after, crate::undo::sections_for(name))
                .into_iter()
                .filter(|i| i.section != "apps" || target_app.as_deref().is_none_or(|t| i.label.to_lowercase() == t))
                .collect();
        }
        change.ok = r.is_ok();
        if !change.undoable() && change.reason.is_empty() {
            change.reason = if r.is_ok() { "Nothing to undo".into() } else { "The action failed before it changed anything".into() };
        }
        if change.undoable() {
            change.reason.clear();
        }
        self.rec.push(change);
        r
    }

    async fn note_created(&mut self, change: &mut crate::undo::Change) {
        let v = Vault::load();
        let Some(host) = v.host_by_id(&change.host_id).cloned() else { return };
        for step in &mut change.steps {
            if let crate::undo::Step::Snapshot { path, after, .. } = step {
                if let Ok(h) = self.ssh(&host, &v).await {
                    *after = crate::undo::fingerprint(&h, path).await;
                }
            }
            if let crate::undo::Step::RemoveNew { dir, before, created } = step {
                if let Ok(c) = self.sftp(&host, &v).await {
                    if let Ok(now) = ssh::list_dir(&c.sftp, dir).await {
                        *created = Some(now.into_iter().map(|e| e.name).filter(|n| !before.contains(n)).collect());
                    }
                }
            }
        }
    }

    async fn dispatch(&mut self, name: &str, a: &Value, mut v: Vault) -> Result<Value> {
        let base = v.clone();
        let secrets = v.settings.agent.allow_secrets;
        match name {
            "list_hosts" => {
                let q = opt(a, "query").unwrap_or_default();
                let g = opt(a, "group");
                let list: Vec<Value> = v.hosts.iter().filter(|h| h.matches(&q)).filter(|h| g.as_ref().map(|g| &h.group == g).unwrap_or(true)).map(|h| host_json(h, &v)).collect();
                Ok(json!({"hosts": list, "groups": v.groups()}))
            }
            "get_host" => {
                let h = self.host(&v, arg(a, "host")?)?;
                let mut j = host_json(&h, &v);
                if secrets {
                    j["password"] = json!(h.password);
                }
                Ok(j)
            }
            "add_host" | "update_host" => {
                let mut h = if name == "add_host" { Host { agent_access: true, ..Default::default() } } else { self.host(&v, arg(a, "host")?)? };
                if name == "update_host" {
                    keeps_limits(&v, &h)?;
                }
                let old_target = (h.address.clone(), h.port, h.username.clone());
                if let Some(x) = opt(a, "address") {
                    match Host::parse_quick(&x) {
                        Some(q) if x.contains('@') || x.contains(':') => {
                            h.address = q.address;
                            if !q.username.is_empty() {
                                h.username = q.username;
                            }
                            h.port = q.port;
                        }
                        _ => h.address = x.trim().to_string(),
                    }
                }
                if let Some(x) = opt(a, "label") {
                    h.label = x;
                }
                if let Some(x) = port_of(a, "port")? {
                    h.port = x;
                }
                if let Some(x) = opt(a, "username") {
                    h.username = x;
                }
                if let Some(x) = opt(a, "password") {
                    if !secrets {
                        bail!("The user does not allow agents to set passwords. Ask them to enter it in the app, or use a key (generate_key + install_key_on_host).");
                    }
                    h.password = x;
                }
                if let Some(x) = opt(a, "key") {
                    h.key_id = if x.is_empty() { String::new() } else { v.find_key(&x).map(|k| k.id.clone()).ok_or_else(|| anyhow!("No key named {x}"))? };
                }
                if let Some(x) = opt(a, "group") {
                    h.group = x;
                }
                if let Some(t) = a["tags"].as_array() {
                    h.tags = t.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
                }
                if let Some(x) = opt(a, "notes") {
                    h.notes = x;
                }
                if let Some(x) = opt(a, "startup_snippet") {
                    if !x.is_empty() && x != h.startup_snippet && !v.settings.agent.allow_exec {
                        bail!("Not allowed: a startup snippet runs commands on the server, and the user has disabled running commands for agents.");
                    }
                    h.startup_snippet = x;
                }
                if let Some(x) = a["favorite"].as_bool() {
                    h.favorite = x;
                }
                if h.address.is_empty() {
                    bail!("address is required");
                }
                if name == "update_host" && !secrets && !h.password.is_empty() && (h.address.clone(), h.port, h.username.clone()) != old_target {
                    bail!("This host has a saved password and the user does not allow agents to handle secrets, so an agent can't change its address, port or user.");
                }
                if h.label.is_empty() {
                    h.label = h.address.clone();
                }
                let mut limits = h.clone();
                model::limit_like(&v.hosts, &mut limits);
                if !limits.agent_access || limits.agent_read_only && !h.agent_read_only {
                    bail!("The user has already saved this address and limited what agents may do on it, so an agent can't point another entry at it.");
                }
                h.production = limits.production;
                match v.hosts.iter_mut().find(|x| x.id == h.id) {
                    Some(x) => *x = h.clone(),
                    None => v.hosts.push(h.clone()),
                }
                v.save_over(&base)?;
                Ok(json!({"saved": host_json(&h, &v)}))
            }
            "delete_host" => {
                let h = self.host(&v, arg(a, "host")?)?;
                keeps_limits(&v, &h)?;
                v.remove_host(&h.id);
                v.save_over(&base)?;
                Ok(json!({"deleted": h.display_name()}))
            }
            "list_snippets" => Ok(json!(v.snippets.iter().map(|s| json!({"id": s.id, "name": s.name, "command": s.command, "description": s.description})).collect::<Vec<_>>())),
            "save_snippet" => {
                let nm = arg(a, "name")?.to_string();
                let cmd = arg(a, "command")?.to_string();
                let desc = opt(a, "description").unwrap_or_default();
                if !v.settings.agent.allow_exec {
                    let existing = v.snippets.iter().find(|s| s.name.eq_ignore_ascii_case(&nm));
                    let runs_on_open = v.hosts.iter().any(|h| {
                        !h.startup_snippet.is_empty() && (h.startup_snippet.eq_ignore_ascii_case(&nm) || existing.is_some_and(|s| s.id == h.startup_snippet || s.name.eq_ignore_ascii_case(&h.startup_snippet)))
                    });
                    if runs_on_open {
                        bail!("Not allowed: “{nm}” runs when a terminal opens, and the user has disabled running commands for agents.");
                    }
                }
                match v.snippets.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&nm)) {
                    Some(s) => {
                        s.command = cmd;
                        if !desc.is_empty() {
                            s.description = desc;
                        }
                    }
                    None => v.snippets.push(Snippet { name: nm.clone(), command: cmd, description: desc, ..Default::default() }),
                }
                v.save_over(&base)?;
                Ok(json!({"saved": nm}))
            }
            "delete_snippet" => {
                let s = v.find_snippet(arg(a, "snippet")?).cloned().ok_or_else(|| anyhow!("No such snippet"))?;
                v.snippets.retain(|x| x.id != s.id);
                v.save_over(&base)?;
                Ok(json!({"deleted": s.name}))
            }
            "list_keys" => Ok(json!(v.keys.iter().map(|k| {
                let mut j = json!({"id": k.id, "name": k.name, "public_key": k.public_key, "fingerprint": k.fingerprint, "created": k.created,
                    "used_by": v.hosts.iter().filter(|h| h.key_id == k.id).map(|h| h.display_name()).collect::<Vec<_>>()});
                if secrets { j["private_key"] = json!(k.private_key); }
                j
            }).collect::<Vec<_>>())),
            "generate_key" => {
                let k = ssh::generate_key(arg(a, "name")?, &opt(a, "type").unwrap_or_else(|| "ed25519".into()))?;
                let out = json!({"name": k.name, "public_key": k.public_key, "fingerprint": k.fingerprint});
                v.keys.push(k);
                v.save_over(&base)?;
                Ok(out)
            }
            "get_public_key" => {
                let k = v.find_key(arg(a, "key")?).ok_or_else(|| anyhow!("No such key"))?;
                Ok(json!(k.public_key))
            }
            "install_key_on_host" => {
                let k = v.find_key(arg(a, "key")?).cloned().ok_or_else(|| anyhow!("No such key"))?;
                let h = self.host(&v, arg(a, "host")?)?;
                let handle = self.ssh(&h, &v).await?;
                let r = ssh::install_public_key(&handle, &k.public_key).await?;
                if r.exit_code != Some(0) {
                    bail!("Install failed: {}", r.stderr.trim());
                }
                if a["use_for_login"].as_bool().unwrap_or(true) {
                    Vault::change(|v| {
                        if let Some(x) = v.hosts.iter_mut().find(|x| x.id == h.id) {
                            x.key_id = k.id.clone();
                        }
                        Ok(())
                    })?;
                }
                Ok(json!(format!("Key {} installed on {}", k.name, h.display_name())))
            }
            "delete_key" => {
                let k = v.find_key(arg(a, "key")?).cloned().ok_or_else(|| anyhow!("No such key"))?;
                v.keys.retain(|x| x.id != k.id);
                for h in v.hosts.iter_mut().filter(|h| h.key_id == k.id) {
                    h.key_id.clear();
                }
                v.save_over(&base)?;
                Ok(json!({"deleted": k.name}))
            }
            "list_port_forwards" => Ok(json!(v.forwards.iter().map(|f| json!({"id": f.id, "name": f.name, "host": v.host_by_id(&f.host_id).map(|h| h.display_name()), "kind": f.kind.label(), "rule": f.describe(), "auto_start": f.auto_start})).collect::<Vec<_>>())),
            "save_port_forward" => {
                let nm = arg(a, "name")?.to_string();
                let h = self.host(&v, arg(a, "host")?)?;
                let mut f = v.forwards.iter().find(|f| f.name.eq_ignore_ascii_case(&nm)).cloned().unwrap_or_default();
                self.may_edit_rule(&v, &f)?;
                f.name = nm;
                f.host_id = h.id.clone();
                f.kind = if opt(a, "kind").map(|k| k.to_lowercase().starts_with('d')).unwrap_or(false) { ForwardKind::Dynamic } else { ForwardKind::Local };
                if let Some(x) = opt(a, "bind_address") {
                    f.bind_address = x.trim().to_string();
                }
                if !is_loopback(&f.bind_address) {
                    bail!("Agents may only create tunnels that listen on this computer (127.0.0.1 or localhost). Ask the user to set other listen addresses in the app.");
                }
                f.bind_port = port_of(a, "bind_port")?.ok_or_else(|| anyhow!("bind_port is required"))?;
                if let Some(x) = opt(a, "dest_host") {
                    f.dest_host = x;
                }
                if let Some(x) = port_of(a, "dest_port")? {
                    f.dest_port = x;
                }
                if let Some(x) = a["auto_start"].as_bool() {
                    f.auto_start = x;
                }
                let d = f.describe();
                match v.forwards.iter_mut().find(|x| x.id == f.id) {
                    Some(x) => *x = f,
                    None => v.forwards.push(f),
                }
                v.save_over(&base)?;
                Ok(json!({"saved": d, "hint": "Start it with app_start_tunnel (the app must be open)."}))
            }
            "delete_port_forward" => {
                let f: PortForward = v.find_forward(arg(a, "forward")?).cloned().ok_or_else(|| anyhow!("No such rule"))?;
                self.may_edit_rule(&v, &f)?;
                v.forwards.retain(|x| x.id != f.id);
                v.save_over(&base)?;
                Ok(json!({"deleted": f.name}))
            }
            "list_known_hosts" => Ok(serde_json::to_value(&v.known_hosts)?),
            "forget_known_host" => {
                let addr = arg(a, "address")?.to_string();
                let port = port_of(a, "port")?.unwrap_or(22);
                for h in v.hosts.iter().filter(|h| h.port == port && h.address.trim().eq_ignore_ascii_case(&addr)) {
                    self.may_use(h, &limited(&v, h))?;
                }
                let before = v.known_hosts.len();
                v.known_hosts.retain(|k| !(k.host.eq_ignore_ascii_case(&addr) && k.port == port));
                v.save_over(&base)?;
                Ok(json!({"removed": before - v.known_hosts.len()}))
            }
            "connection_history" => {
                let lim = a["limit"].as_u64().unwrap_or(30) as usize;
                Ok(serde_json::to_value(v.history.iter().take(lim).collect::<Vec<_>>())?)
            }
            _ => self.call_remote(name, a, &v).await,
        }
    }
}

fn guard_data_dir(p: &std::path::Path) -> Result<()> {
    if model::touches_data_dir(p) {
        bail!("Agents may not read or write Burrow's own data folder, or a folder that contains it.");
    }
    Ok(())
}

fn is_loopback(addr: &str) -> bool {
    let a = addr.trim().trim_start_matches('[').trim_end_matches(']');
    a.eq_ignore_ascii_case("localhost") || a.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn check_session_access(v: &Vault, a: &Value, need: Need, call: &dyn Fn(&'static str, Value) -> Result<Value>) -> Result<()> {
    let id = a["session_id"].as_u64().ok_or_else(|| anyhow!("session_id is required"))?;
    let list = call("list_sessions", json!({}))?;
    let s = list
        .as_array()
        .and_then(|l| l.iter().find(|s| s["session_id"].as_u64() == Some(id)))
        .ok_or_else(|| anyhow!("No open terminal with id {id}. Use app_list_terminals."))?;
    match s["host_id"].as_str().and_then(|hid| v.host_by_id(hid)) {
        Some(h) if limited(v, h).agent_access && limited(v, h).agent_read_only && need != Need::Read => bail!("The user lets agents only look at “{}” (read only).", h.display_name()),
        Some(h) if limited(v, h).agent_access => Ok(()),
        Some(h) => bail!("Agents may not use “{}”. The user can allow it in Burrow under Agents > Access.", h.display_name()),
        None => bail!("This terminal is on a host that isn't saved in the vault; agents can only use terminals on saved hosts."),
    }
}

async fn wait_job(job: &Arc<Job>, secs: u64) -> Value {
    let start = std::time::Instant::now();
    while !job.is_done() && start.elapsed() < Duration::from_secs(secs) {
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    job.summary(60)
}

fn app_json(app: &AppDef, v: &Vault, secrets: bool) -> Value {
    let env: Value = if secrets {
        json!(app.env.iter().cloned().collect::<HashMap<_, _>>())
    } else {
        json!(app.env.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>())
    };
    json!({
        "name": app.name, "host": v.host_by_id(&app.host_id).map(|h| h.display_name()), "kind": if app.kind == AppKind::Auto { app.detected_kind.label() } else { app.kind.label() },
        "port": app.port, "domain": app.domain, "local_path": app.local_path, "remote_dir": if app.remote_dir.is_empty() { format!("~/apps/{}", app.slug()) } else { app.remote_dir.clone() },
        "start_command": app.start_command, "env": env, "current_release": app.current_release, "last_deploy": app.last_deploy, "last_status": app.last_status,
    })
}

impl Mcp {
    fn app_and_host(&self, v: &Vault, a: &Value) -> Result<(AppDef, Host)> {
        let r = arg(a, "app")?;
        let app = v.find_app(r).cloned().ok_or_else(|| {
            let names: Vec<&str> = v.apps.iter().map(|a| a.name.as_str()).collect();
            anyhow!("No app named “{r}”. Apps: {}", if names.is_empty() { "none yet (use deploy_app)".into() } else { names.join(", ") })
        })?;
        let host = self.host(v, &app.host_id)?;
        Ok((app, host))
    }

    async fn call_deploy(&mut self, name: &str, a: &Value, v: &Vault) -> Result<Value> {
        let secrets = v.settings.agent.allow_secrets;
        let rt = tokio::runtime::Handle::current();
        let wait = a["wait_secs"].as_u64().unwrap_or(120).min(1800);
        match name {
            "job_status" => {
                let id = arg(a, "job_id")?;
                let job = self.jobs.get(id).ok_or_else(|| anyhow!("No job {id} in this session"))?;
                Ok(job.summary(a["lines"].as_u64().unwrap_or(60) as usize))
            }
            "list_apps" => Ok(json!(v.apps.iter().map(|app| app_json(app, v, secrets)).collect::<Vec<_>>())),
            "deploy_app" => {
                let nm = arg(a, "name")?;
                let mut app = v.find_app(nm).cloned().unwrap_or_else(|| AppDef { name: nm.trim().to_string(), ..Default::default() });
                if let Some(h) = opt(a, "host").filter(|s| !s.is_empty()) {
                    app.host_id = self.host(v, &h)?.id;
                }
                if app.host_id.is_empty() {
                    bail!("host is required the first time you deploy “{nm}”");
                }
                let host = self.host(v, &app.host_id)?;
                if let Some(p) = opt(a, "local_path").filter(|s| !s.is_empty()) {
                    app.local_path = p;
                }
                if app.local_path.is_empty() {
                    bail!("local_path is required the first time you deploy “{nm}”");
                }
                guard_data_dir(std::path::Path::new(&app.local_path))?;
                if let Some(x) = port_of(a, "port")? {
                    app.port = x;
                }
                if let Some(k) = opt(a, "kind") {
                    app.kind = AppKind::parse(&k);
                }
                let commands = |a: &AppDef| [&a.install_command, &a.build_command, &a.start_command, &a.before_command, &a.after_command].map(|s| s.clone());
                let commands_before = commands(&app);
                for (key, field) in [("install_command", &mut app.install_command), ("build_command", &mut app.build_command), ("start_command", &mut app.start_command), ("before_command", &mut app.before_command), ("after_command", &mut app.after_command), ("domain", &mut app.domain), ("remote_dir", &mut app.remote_dir), ("health_path", &mut app.health_path)] {
                    if let Some(x) = opt(a, key) {
                        *field = x.trim().to_string();
                    }
                }
                if commands(&app) != commands_before && !v.settings.agent.allow_exec {
                    bail!("Not allowed: custom install, build, start, before or after commands run on the server, and the user has disabled running commands for agents. Deploy without them, or ask the user.");
                }
                deploy::check_domain(&app.domain)?;
                deploy::check_remote_dir(&app.remote_dir)?;
                deploy::check_health_path(&app.health_path)?;
                if let Some(env) = a["env"].as_object() {
                    for (k, val) in env {
                        let val = val.as_str().map(String::from).unwrap_or_else(|| val.to_string());
                        match app.env.iter_mut().find(|(ek, _)| ek == k) {
                            Some(e) => e.1 = val,
                            None => app.env.push((k.clone(), val)),
                        }
                    }
                }
                deploy::check_env(&app.env)?;
                if a["plan"].as_bool().unwrap_or(false) {
                    let mut p = deploy::plan(&app)?;
                    p["host"] = json!(host.display_name());
                    if !app.current_release.is_empty() {
                        p["changes"] = crate::release_diff::changes(&host, v, &app).await.unwrap_or_else(|e| json!({"error": e.to_string()}));
                    }
                    p["note"] = json!("Nothing was changed. Call deploy_app again without plan to deploy.");
                    return Ok(p);
                }
                let v2 = Vault::change(|v| {
                    match v.apps.iter_mut().find(|x| x.id == app.id) {
                        Some(x) => *x = app.clone(),
                        None => v.apps.push(app.clone()),
                    }
                    Ok(v.clone())
                })?;
                let job = deploy::spawn(&rt, &format!("Deploy {}", app.name), |job| deploy::deploy(job, host, v2, app));
                self.jobs.insert(job.id.clone(), job.clone());
                Ok(wait_job(&job, wait).await)
            }
            "app_status" => {
                let (app, host) = self.app_and_host(v, a)?;
                deploy::status(&host, v, &app).await
            }
            "app_logs" => {
                let (app, host) = self.app_and_host(v, a)?;
                Ok(Value::String(deploy::logs(&host, v, &app, a["lines"].as_u64().unwrap_or(100) as u32).await?))
            }
            "app_restart" => {
                let (app, host) = self.app_and_host(v, a)?;
                deploy::restart(&host, v, &app).await
            }
            "app_rollback" => {
                let (app, host) = self.app_and_host(v, a)?;
                let to = opt(a, "release");
                let vc = v.clone();
                let job = deploy::spawn(&rt, &format!("Roll back {}", app.name), |job| deploy::rollback(job, host, vc, app, to));
                self.jobs.insert(job.id.clone(), job.clone());
                Ok(wait_job(&job, wait).await)
            }
            "app_remove" => {
                let (app, host) = self.app_and_host(v, a)?;
                let r = deploy::remove(&host, v, &app, a["delete_files"].as_bool().unwrap_or(false)).await?;
                Vault::change(|v| {
                    v.apps.retain(|x| x.id != app.id);
                    Ok(())
                })?;
                Ok(r)
            }
            "set_app_env" => {
                let (mut app, host) = self.app_and_host(v, a)?;
                if let Some(set) = a["set"].as_object() {
                    for (k, val) in set {
                        let val = val.as_str().map(String::from).unwrap_or_else(|| val.to_string());
                        match app.env.iter_mut().find(|(ek, _)| ek == k) {
                            Some(e) => e.1 = val,
                            None => app.env.push((k.clone(), val)),
                        }
                    }
                }
                let unset = str_list(a, "unset");
                app.env.retain(|(k, _)| !unset.contains(k));
                deploy::check_env(&app.env)?;
                Vault::change(|v| {
                    if let Some(x) = v.apps.iter_mut().find(|x| x.id == app.id) {
                        x.env = app.env.clone();
                    }
                    Ok(())
                })?;
                let mut r = deploy::apply_env(&host, v, &app).await?;
                r["variables"] = json!(app.env.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>());
                Ok(r)
            }
            "expose_app" => {
                let (mut app, host) = self.app_and_host(v, a)?;
                if let Some(d) = opt(a, "domain").filter(|d| !d.trim().is_empty()) {
                    app.domain = d.trim().to_string();
                    deploy::check_domain(&app.domain)?;
                    Vault::change(|v| {
                        if let Some(x) = v.apps.iter_mut().find(|x| x.id == app.id) {
                            x.domain = app.domain.clone();
                        }
                        Ok(())
                    })?;
                }
                let open_port = a["open_port"].as_bool().unwrap_or(false);
                let vc = v.clone();
                let job = deploy::spawn(&rt, &format!("Expose {}", app.name), |job| deploy::expose(job, host, vc, app, open_port));
                self.jobs.insert(job.id.clone(), job.clone());
                Ok(wait_job(&job, wait).await)
            }
            "prepare_server" => {
                let host = self.host(v, arg(a, "host")?)?;
                let comps = str_list(a, "components").into_iter().map(|c| c.to_lowercase()).collect();
                let check_only = a["check_only"].as_bool().unwrap_or(false);
                let vc = v.clone();
                let job = deploy::spawn(&rt, &format!("Prepare {}", host.display_name()), |job| deploy::prepare_server(job, host, vc, comps, check_only));
                self.jobs.insert(job.id.clone(), job.clone());
                Ok(wait_job(&job, wait.max(if check_only { 30 } else { 300 })).await)
            }
            "sync_folder" => {
                let host = self.host(v, arg(a, "host")?)?;
                let local = std::path::PathBuf::from(arg(a, "local_path")?);
                guard_data_dir(&local)?;
                deploy::sync_folder(&host, v, &local, arg(a, "remote_path")?, a["delete"].as_bool().unwrap_or(false)).await
            }
            _ => Err(anyhow!("Unknown tool {name}")),
        }
    }
}

fn str_list(a: &Value, k: &str) -> Vec<String> {
    a[k].as_array().map(|x| x.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn tracked(name: &str, need: Need, a: &Value) -> bool {
    if need == Need::Read {
        return false;
    }
    if matches!(name, "app_notify" | "app_open_terminal" | "app_close_terminal" | "app_start_tunnel" | "app_stop_tunnel" | "app_open_file_browser") {
        return false;
    }
    !(name == "deploy_app" && a["plan"].as_bool() == Some(true)) && !(name == "prepare_server" && a["check_only"].as_bool() == Some(true))
}

impl Mcp {
    async fn capture(&mut self, c: &mut crate::undo::Change, name: &str, a: &Value, v: &Vault) {
        use crate::undo::{self, Snap, Step};
        let app_of = |v: &Vault| -> Option<AppDef> { a["app"].as_str().or(a["name"].as_str()).and_then(|r| v.find_app(r)).cloned() };
        let host_ref = match name {
            "deploy_app" | "app_rollback" | "app_restart" | "app_remove" | "set_app_env" | "expose_app" => app_of(v).map(|app| app.host_id).or_else(|| a["host"].as_str().map(String::from)),
            _ => a["host"].as_str().map(String::from),
        };
        let Some(host) = host_ref.and_then(|r| self.host(v, &r).ok()) else {
            if matches!(name, "run_command_on_many" | "run_snippet") {
                c.reason = "Commands can't be undone automatically".into();
            }
            return;
        };
        let host = Some(host);
        if let Some(h) = &host {
            c.host_id = h.id.clone();
            c.host = h.display_name();
        }
        let session = self.rec.session.id.clone();
        let id = c.id.clone();
        let snap = |s: Snap, c: &mut crate::undo::Change| match s {
            Snap::Saved(st) | Snap::Missing(st) => c.steps.push(st),
            Snap::Skipped(why) => c.reason = why,
        };
        let res: Result<()> = async {
            match name {
                "write_file" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let path = arg(a, "path")?.to_string();
                    let conn = self.sftp(&h, v).await?;
                    let meta = conn.sftp.metadata(path.clone()).await.ok();
                    let content = a["content"].as_str().unwrap_or("").as_bytes().to_vec();
                    let append = a["append"].as_bool().unwrap_or(false);
                    match meta {
                        None => {
                            let new = undo::save_blob(&session, &content)?;
                            c.steps.push(Step::File { path, old: None, new, mode: None });
                        }
                        Some(m) if m.is_regular() && m.size.unwrap_or(0) <= undo::FILE_LIMIT => {
                            let old = conn.sftp.read(path.clone()).await.map_err(|e| anyhow!("{e}"))?;
                            let mut after = if append { old.clone() } else { vec![] };
                            after.extend_from_slice(&content);
                            let old_blob = undo::save_blob(&session, &old)?;
                            let new = undo::save_blob(&session, &after)?;
                            c.steps.push(Step::File { path, old: Some(old_blob), new, mode: m.permissions });
                        }
                        Some(_) => {
                            let handle = self.ssh(&h, v).await?;
                            snap(undo::snapshot(&handle, &path, &id, 0).await, c);
                        }
                    }
                }
                "upload" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let conn = self.sftp(&h, v).await?;
                    let local = std::path::PathBuf::from(arg(a, "local_path")?);
                    let mut remote = arg(a, "remote_path")?.to_string();
                    let is_dir = remote.ends_with('/') || conn.sftp.metadata(remote.clone()).await.map(|m| m.is_dir()).unwrap_or(false);
                    if is_dir {
                        remote = ssh::join_remote(&remote, &local.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
                    }
                    let handle = self.ssh(&h, v).await?;
                    snap(undo::snapshot(&handle, &remote, &id, 0).await, c);
                }
                "delete_path" | "sync_folder" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let path = arg(a, if name == "delete_path" { "path" } else { "remote_path" })?.to_string();
                    let handle = self.ssh(&h, v).await?;
                    snap(undo::snapshot(&handle, &path, &id, 0).await, c);
                }
                "copy_path" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let (from, to) = (arg(a, "from")?, arg(a, "to")?);
                    let handle = self.ssh(&h, v).await?;
                    let into = ssh::exec(&handle, &format!("[ -d {} ]", ssh::shell_quote(to)), Duration::from_secs(20), None).await.map(|r| r.exit_code == Some(0)).unwrap_or(false);
                    let target = if into { ssh::join_remote(to, from.trim_end_matches('/').rsplit('/').next().unwrap_or(from)) } else { to.to_string() };
                    snap(undo::snapshot(&handle, &target, &id, 0).await, c);
                }
                "compress" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let target = ssh::join_remote(arg(a, "folder")?, arg(a, "archive")?);
                    let handle = self.ssh(&h, v).await?;
                    snap(undo::snapshot(&handle, &target, &id, 0).await, c);
                }
                "move_path" => c.steps.push(Step::Move { from: arg(a, "from")?.into(), to: arg(a, "to")?.into() }),
                "make_directory" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let handle = self.ssh(&h, v).await?;
                    match undo::first_missing_dir(&handle, arg(a, "path")?).await {
                        Some(p) => c.steps.push(Step::RemoveEmptyDirs { path: p }),
                        None => c.reason = "The folder already existed".into(),
                    }
                }
                "extract" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let dir = ssh::parent_remote(arg(a, "archive")?);
                    let conn = self.sftp(&h, v).await?;
                    let before = ssh::list_dir(&conn.sftp, &dir).await?.into_iter().map(|e| e.name).collect();
                    c.steps.push(Step::RemoveNew { dir, before, created: None });
                }
                "set_permissions" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let path = arg(a, "path")?;
                    let handle = self.ssh(&h, v).await?;
                    let step = if a["recursive"].as_bool().unwrap_or(false) { undo::save_modes(&handle, path, &id).await? } else { undo::current_mode(&handle, path).await? };
                    c.steps.push(step);
                }
                "install_key_on_host" => {
                    let h = host.clone().ok_or_else(|| anyhow!("no host"))?;
                    let k = v.find_key(arg(a, "key")?).cloned().ok_or_else(|| anyhow!("no key"))?;
                    let handle = self.ssh(&h, v).await?;
                    if !undo::key_present(&handle, &k.public_key).await {
                        c.steps.push(Step::AuthorizedKey { key: k.public_key.trim().to_string() });
                    }
                }
                "deploy_app" | "app_rollback" => match app_of(v) {
                    Some(app) if !app.current_release.is_empty() => c.steps.push(Step::Release { app_id: app.id, release: app.current_release }),
                    _ => c.note = "This was the first deploy of the app: undo only removes it from Burrow. Remove it on the Apps page to stop it on the server.".into(),
                },
                "set_app_env" => {
                    if let Some(app) = app_of(v) {
                        c.steps.push(Step::Env { app_id: app.id });
                    }
                }
                "app_remove" => c.note = if a["delete_files"].as_bool().unwrap_or(false) { "Undo brings back Burrow's record of the app, but its files were deleted: deploy it again." } else { "Undo brings back Burrow's record of the app. Deploy it again to start it." }.into(),
                "app_restart" => c.reason = "A restart has nothing to undo".into(),
                "expose_app" => c.reason = "Domain and firewall changes are not undone automatically".into(),
                "prepare_server" => c.reason = "Installed software is not removed automatically".into(),
                "download" => c.reason = "Files saved on this computer are not tracked".into(),
                "run_command" | "run_command_on_many" | "run_snippet" => c.reason = "Commands can't be undone automatically".into(),
                "app_send_input" | "app_run_in_terminal" => c.reason = "Typing in a terminal can't be undone automatically".into(),
                _ => {}
            }
            Ok(())
        }
        .await;
        if let Err(e) = res {
            if c.steps.is_empty() && c.reason.is_empty() {
                c.reason = format!("Could not prepare an undo: {e}");
            }
        }
    }
}

impl Mcp {
    async fn call_remote(&mut self, name: &str, a: &Value, v: &Vault) -> Result<Value> {
        if matches!(name, "deploy_app" | "job_status" | "list_apps" | "app_status" | "app_logs" | "app_restart" | "app_rollback" | "app_remove" | "set_app_env" | "expose_app" | "prepare_server" | "sync_folder") {
            return self.call_deploy(name, a, v).await;
        }
        let q = ssh::shell_quote;
        match name {
            "test_connection" => {
                let h = self.host(v, arg(a, "host")?)?;
                self.conns.remove(&ssh::login_key(&h));
                let t = std::time::Instant::now();
                let r = self.sh(&h, v, "echo ok; uname -sr 2>/dev/null; whoami", 20).await?;
                Ok(json!({"ok": true, "ms": t.elapsed().as_millis() as u64, "output": r.stdout.trim()}))
            }
            "run_command" => {
                let h = self.host(v, arg(a, "host")?)?;
                let mut cmd = arg(a, "command")?.to_string();
                if let Some(cwd) = opt(a, "cwd").filter(|s| !s.is_empty()) {
                    cmd = in_folder(&cwd, &cmd);
                }
                let secs = seconds(a);
                let handle = self.ssh(&h, v).await?;
                let stdin = opt(a, "stdin");
                let r = ssh::exec(&handle, &cmd, Duration::from_secs(secs), stdin.as_deref().map(|s| s.as_bytes())).await?;
                self.failed = r.exit_code != Some(0);
                Ok(Value::String(exec_text(&r)))
            }
            "run_command_on_many" | "run_snippet" => {
                let (cmd, refs) = if name == "run_snippet" {
                    (arg(a, "command")?.to_string(), str_list(a, "hosts"))
                } else {
                    let mut refs = str_list(a, "hosts");
                    if let Some(g) = opt(a, "group") {
                        refs.extend(v.hosts.iter().filter(|h| h.group.eq_ignore_ascii_case(&g)).map(|h| h.id.clone()));
                    }
                    (arg(a, "command")?.to_string(), refs)
                };
                if refs.is_empty() {
                    bail!("Give hosts (or a group)");
                }
                let secs = seconds(a);
                let mut tasks = vec![];
                let mut hosts = vec![];
                for r in refs {
                    match self.host(v, &r) {
                        Ok(h) => hosts.push(h),
                        Err(e) => tasks.push((r.clone(), None, Some(e.to_string()))),
                    }
                }
                let links = self.ssh_many(&hosts, v).await;
                for (h, link) in hosts.into_iter().zip(links) {
                    match link {
                        Ok(handle) => {
                            let cmd = cmd.clone();
                            let jh = tokio::spawn(async move { ssh::exec(&handle, &cmd, Duration::from_secs(secs), None).await });
                            tasks.push((h.display_name(), Some(jh), None));
                        }
                        Err(e) => tasks.push((h.display_name(), None, Some(e.to_string()))),
                    }
                }
                let mut results: Vec<(String, String, bool)> = vec![];
                for (label, jh, err) in tasks {
                    let (text, ok) = match (jh, err) {
                        (Some(j), _) => match j.await {
                            Ok(Ok(r)) => (exec_text(&r), r.exit_code == Some(0)),
                            Ok(Err(e)) => (format!("error: {e}\n"), false),
                            Err(e) => (format!("error: {e}\n"), false),
                        },
                        (None, Some(e)) => (format!("error: {e}\n"), false),
                        _ => (String::new(), false),
                    };
                    results.push((label, text, ok));
                }
                self.failed = results.iter().any(|r| !r.2);
                Ok(Value::String(crate::fleet::as_text(&crate::fleet::group(&results))))
            }
            "server_state" => {
                let h = self.host(v, arg(a, "host")?)?;
                let history = crate::inventory::load(&h.id);
                let fresh = history.last().and_then(|s| crate::clock::seconds_since(&s.at)).is_some_and(|s| s < 3600.0);
                if fresh && !a["refresh"].as_bool().unwrap_or(false) {
                    let n = history.len();
                    return Ok(crate::inventory_page::summary(&history[n - 1], if n > 1 { history.get(n - 2) } else { None }));
                }
                let (snap, prev) = crate::inventory::scan(&h, v).await?;
                Ok(crate::inventory_page::summary(&snap, prev.as_ref()))
            }
            "list_services" | "service_logs" => {
                use crate::services::Kind;
                let parse = |k: &str| match k.trim().to_lowercase().as_str() {
                    "pm2" => Some(Kind::Pm2),
                    "docker" => Some(Kind::Docker),
                    "systemd" | "systemctl" | "service" => Some(Kind::Systemd),
                    _ => None,
                };
                let h = self.host(v, arg(a, "host")?)?;
                let handle = self.ssh(&h, v).await?;
                if name == "service_logs" {
                    let kind = parse(arg(a, "kind")?).ok_or_else(|| anyhow!("kind must be pm2, docker or systemd"))?;
                    let lines = a["lines"].as_u64().unwrap_or(100).clamp(1, 2000) as u32;
                    return Ok(Value::String(crate::services::logs(&handle, kind, arg(a, "name")?, lines).await?));
                }
                let mut kinds: Vec<Kind> = str_list(a, "kinds").iter().filter_map(|k| parse(k)).collect();
                if kinds.is_empty() {
                    kinds = vec![Kind::Pm2, Kind::Docker, Kind::Systemd];
                }
                let l = crate::services::fetch(&handle, &kinds).await;
                let show = |r: &Option<std::result::Result<Vec<crate::services::Service>, String>>, only_active: bool| -> Value {
                    match r {
                        None => Value::Null,
                        Some(Err(e)) => json!({"error": e}),
                        Some(Ok(v)) => json!(v.iter().filter(|s| !only_active || s.running || s.failed).map(|s| json!({"name": s.name, "status": s.status, "running": s.running, "failed": s.failed, "cpu_percent": s.cpu, "memory_bytes": s.mem, "restarts": s.restarts, "uptime": s.uptime, "detail": s.detail})).collect::<Vec<_>>()),
                    }
                };
                Ok(json!({"host": h.display_name(), "pm2": show(&l.pm2, false), "docker": show(&l.docker, false), "systemd_running_or_failed": show(&l.systemd, true)}))
            }
            "server_overview" => {
                let h = self.host(v, arg(a, "host")?)?;
                let cmd = "echo '## system'; (. /etc/os-release 2>/dev/null && echo \"$PRETTY_NAME\"); uname -srm; echo; echo '## uptime'; uptime; echo; echo '## cpus'; nproc 2>/dev/null; echo; echo '## memory'; free -h 2>/dev/null; echo; echo '## disks'; df -h -x tmpfs -x devtmpfs 2>/dev/null || df -h; echo; echo '## top processes'; ps aux --sort=-%cpu 2>/dev/null | head -n 11; echo; echo '## listening ports'; (ss -tulpn 2>/dev/null || netstat -tulpn 2>/dev/null) | head -n 30";
                let r = self.sh(&h, v, cmd, 60).await?;
                Ok(Value::String(r.stdout + &r.stderr))
            }
            "list_directory" => {
                let h = self.host(v, arg(a, "host")?)?;
                let c = self.sftp(&h, v).await?;
                let path = match opt(a, "path").filter(|s| !s.is_empty()) {
                    Some(p) => p,
                    None => c.sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into()),
                };
                let hidden = a["show_hidden"].as_bool().unwrap_or(true);
                let list = ssh::list_dir(&c.sftp, &path).await?;
                let items: Vec<Value> = list
                    .into_iter()
                    .filter(|e| hidden || !e.name.starts_with('.'))
                    .map(|e| json!({"name": e.name, "type": if e.is_dir { "folder" } else if e.is_link { "link" } else { "file" }, "size": e.size, "modified": e.modified, "permissions": e.permissions}))
                    .collect();
                Ok(json!({"path": path, "items": items}))
            }
            "read_file" => {
                let h = self.host(v, arg(a, "host")?)?;
                let c = self.sftp(&h, v).await?;
                let path = arg(a, "path")?.to_string();
                let real = c.sftp.canonicalize(path.clone()).await.unwrap_or_default();
                self.no_hidden_secret(v, &path, &real)?;
                let max = a["max_bytes"].as_u64().unwrap_or(200_000) as usize;
                use tokio::io::AsyncReadExt;
                let f = c.sftp.open(path.clone()).await.map_err(|e| anyhow!("Cannot read {path}: {e}"))?;
                let mut data = Vec::new();
                f.take(max as u64 + 1).read_to_end(&mut data).await.map_err(|e| anyhow!("Cannot read {path}: {e}"))?;
                if data.len() > max {
                    data.truncate(max);
                    let total = c.sftp.metadata(path.clone()).await.ok().and_then(|m| m.size).map(|n| n.to_string()).unwrap_or_else(|| "more".into());
                    let text = String::from_utf8_lossy(&data).to_string();
                    return Ok(Value::String(format!("{text}\n… [showing {max} of {total} bytes]")));
                }
                Ok(Value::String(String::from_utf8_lossy(&data).to_string()))
            }
            "write_file" => {
                let h = self.host(v, arg(a, "host")?)?;
                let c = self.sftp(&h, v).await?;
                let path = arg(a, "path")?.to_string();
                let content = a["content"].as_str().unwrap_or("").to_string();
                let mut data = Vec::new();
                if a["append"].as_bool().unwrap_or(false) && c.sftp.try_exists(path.clone()).await.unwrap_or(true) {
                    data = c.sftp.read(path.clone()).await.map_err(|e| anyhow!("Cannot append to {path}: {e}"))?;
                }
                data.extend_from_slice(content.as_bytes());
                ssh::write_remote(&c, &path, &data).await?;
                Ok(json!({"written": path, "bytes": data.len()}))
            }
            "upload" => {
                let h = self.host(v, arg(a, "host")?)?;
                let c = self.sftp(&h, v).await?;
                let local = std::path::PathBuf::from(arg(a, "local_path")?);
                if !local.exists() {
                    bail!("{} does not exist on this computer", local.display());
                }
                guard_data_dir(&local)?;
                let mut remote = arg(a, "remote_path")?.to_string();
                let is_dir = remote.ends_with('/') || c.sftp.metadata(remote.clone()).await.map(|m| m.is_dir()).unwrap_or(false);
                if is_dir {
                    remote = ssh::join_remote(&remote, &local.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
                }
                let prog = ssh::Progress::default();
                crate::transfer::upload(&c, &local, &remote, &prog).await?;
                Ok(json!({"uploaded_to": remote, "bytes": prog.done.load(std::sync::atomic::Ordering::Relaxed), "files": prog.files.load(std::sync::atomic::Ordering::Relaxed)}))
            }
            "download" => {
                let h = self.host(v, arg(a, "host")?)?;
                let c = self.sftp(&h, v).await?;
                let remote = arg(a, "remote_path")?.to_string();
                let real = c.sftp.canonicalize(remote.clone()).await.unwrap_or_default();
                self.no_hidden_secret(v, &remote, &real)?;
                let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or("download").to_string();
                let mut local = match opt(a, "local_path").filter(|s| !s.is_empty()) {
                    Some(p) => std::path::PathBuf::from(p),
                    None => model::agent_downloads(),
                };
                if local.is_dir() {
                    local = local.join(ssh::safe_local_name(&name)?);
                }
                guard_data_dir(&local)?;
                let prog = ssh::Progress::default();
                crate::transfer::download(&c, &remote, &local, &prog).await?;
                Ok(json!({"saved_to": local.display().to_string(), "bytes": prog.done.load(std::sync::atomic::Ordering::Relaxed), "files": prog.files.load(std::sync::atomic::Ordering::Relaxed)}))
            }
            "make_directory" => {
                let h = self.host(v, arg(a, "host")?)?;
                self.sh_ok(&h, v, &format!("mkdir -p -- {}", q(arg(a, "path")?))).await?;
                Ok(json!({"created": arg(a, "path")?}))
            }
            "delete_path" => {
                let h = self.host(v, arg(a, "host")?)?;
                let p = arg(a, "path")?;
                if !crate::undo::safe_target(p) {
                    bail!("Refusing to delete {p}");
                }
                let c = self.sftp(&h, v).await?;
                ssh::remove_tree(&c, p).await?;
                Ok(json!({"deleted": p}))
            }
            "move_path" => {
                let h = self.host(v, arg(a, "host")?)?;
                self.no_hidden_secrets(v, &h, &[arg(a, "from")?.to_string()]).await?;
                let c = self.sftp(&h, v).await?;
                c.sftp.rename(arg(a, "from")?.to_string(), arg(a, "to")?.to_string()).await.map_err(|e| anyhow!("Move failed: {e}"))?;
                Ok(json!({"moved_to": arg(a, "to")?}))
            }
            "copy_path" => {
                let h = self.host(v, arg(a, "host")?)?;
                self.no_hidden_secrets(v, &h, &[arg(a, "from")?.to_string()]).await?;
                self.sh_ok(&h, v, &format!("cp -a -- {} {}", q(arg(a, "from")?), q(arg(a, "to")?))).await?;
                Ok(json!({"copied_to": arg(a, "to")?}))
            }
            "compress" => {
                let h = self.host(v, arg(a, "host")?)?;
                let items = str_list(a, "items");
                if items.is_empty() {
                    bail!("items is required");
                }
                self.no_hidden_secrets(v, &h, &packed(a)).await?;
                let archive = arg(a, "archive")?.to_string();
                let low = archive.to_lowercase();
                let zip = !(low.ends_with(".tar.gz") || low.ends_with(".tgz"));
                self.sh_ok(&h, v, &crate::files::compress_cmd(arg(a, "folder")?, &items, &archive, zip)).await?;
                Ok(json!({"created": ssh::join_remote(arg(a, "folder")?, &archive)}))
            }
            "extract" => {
                let h = self.host(v, arg(a, "host")?)?;
                let path = arg(a, "archive")?;
                let dir = ssh::parent_remote(path);
                let name = path.rsplit('/').next().unwrap_or(path);
                let folder = self.sh_ok(&h, v, &crate::files::extract_into_cmd(&dir, name)).await?;
                Ok(json!({"extracted_into": ssh::join_remote(&dir, folder.trim())}))
            }
            "set_permissions" => {
                let h = self.host(v, arg(a, "host")?)?;
                let mode = arg(a, "mode")?;
                if mode.len() > 4 || u32::from_str_radix(mode, 8).is_err() || mode.starts_with('+') {
                    bail!("mode must be octal like 755");
                }
                let r = if a["recursive"].as_bool().unwrap_or(false) { "-R " } else { "" };
                self.sh_ok(&h, v, &format!("chmod {r}{mode} -- {}", q(arg(a, "path")?))).await?;
                Ok(json!({"mode": mode}))
            }
            "file_info" => {
                let h = self.host(v, arg(a, "host")?)?;
                let p = q(arg(a, "path")?);
                let out = self.sh_ok(&h, v, &format!("stat -- {p} 2>&1; [ -d {p} ] && du -sh -- {p} 2>/dev/null; file -- {p} 2>/dev/null; true")).await?;
                Ok(Value::String(out))
            }
            "search_files" => {
                let h = self.host(v, arg(a, "host")?)?;
                let max = a["max_results"].as_u64().unwrap_or(200);
                let cmd = search_cmd(arg(a, "folder")?, &opt(a, "name_pattern").unwrap_or_default(), &opt(a, "contains").unwrap_or_default(), max);
                let r = self.sh(&h, v, &cmd, 120).await?;
                Ok(Value::String(if r.stdout.trim().is_empty() { "No matches".into() } else { r.stdout }))
            }
            _ => self.call_app(name, a, v).await,
        }
    }

    async fn call_app(&mut self, name: &str, a: &Value, v: &Vault) -> Result<Value> {
        let a = a.clone();
        let call = |m: &'static str, p: Value| -> Result<Value> { tokio::task::block_in_place(|| bridge_call(m, p)) };
        match name {
            "app_window_status" => match call("status", json!({})) {
                Ok(r) => Ok(json!({"window_open": true, "details": r})),
                Err(_) => Ok(json!({"window_open": false, "hint": "Start Burrow to use app_* tools."})),
            },
            "app_list_terminals" => call("list_sessions", json!({})),
            "app_open_terminal" => {
                let h = self.host(v, arg(&a, "host")?)?;
                if a["command"].as_str().is_some_and(|c| !c.is_empty()) && !v.settings.agent.allow_exec {
                    bail!("Not allowed: the user has disabled running commands for agents.");
                }
                call("open_terminal", json!({"host": h.id, "command": a["command"]}))
            }
            "app_send_input" | "app_run_in_terminal" | "app_close_terminal" | "app_read_terminal" => {
                if name != "app_read_terminal" && !v.settings.agent.allow_exec {
                    bail!("Not allowed: the user has disabled running commands for agents.");
                }
                check_session_access(v, &a, self.need, &call)?;
                let m = match name {
                    "app_send_input" => "send_input",
                    "app_run_in_terminal" => "run_in_terminal",
                    "app_close_terminal" => "close_session",
                    _ => "read_terminal",
                };
                call(m, a.clone())
            }
            "app_list_tunnels" => call("list_forwards", json!({})),
            "app_start_tunnel" => {
                let f = v.find_forward(arg(&a, "forward")?).cloned().ok_or_else(|| anyhow!("No such rule"))?;
                if let Some(h) = v.host_by_id(&f.host_id) {
                    let l = limited(v, h);
                    if !l.agent_access || l.agent_read_only {
                        bail!("The user has blocked agents from starting tunnels on “{}”.", h.display_name());
                    }
                }
                call("start_forward", json!({"forward": f.id}))
            }
            "app_stop_tunnel" => {
                let f = v.find_forward(arg(&a, "forward")?).cloned().ok_or_else(|| anyhow!("No such rule"))?;
                if let Some(h) = v.host_by_id(&f.host_id).filter(|h| !h.agent_access) {
                    bail!("Agents may not use “{}”. The user can allow it in Burrow under Agents > Access.", h.display_name());
                }
                call("stop_forward", json!({"forward": f.id}))
            }
            "app_open_file_browser" => {
                let h = self.host(v, arg(&a, "host")?)?;
                call("open_sftp", json!({"host": h.id}))
            }
            "app_notify" => call("notify", json!({"message": arg(&a, "message")?})),
            _ => Err(anyhow!("Unknown tool {name}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mcp(need: Need) -> Mcp {
        Mcp { need, ..Mcp::new() }
    }

    #[test]
    fn a_blocked_server_cannot_be_reached_through_a_second_entry() {
        let host = |id: &str, address: &str, access: bool| Host { id: id.into(), label: id.into(), address: address.into(), agent_access: access, ..Default::default() };
        let mut v = Vault { hosts: vec![host("bank", "bank.example", false), host("copy", "BANK.example", true), host("by-ip", "10.0.0.5", true), host("free", "free.example", true)], ..Default::default() };
        let known = |h: &str, f: &str| model::KnownHost { host: h.into(), port: 22, fingerprint: f.into(), ..Default::default() };
        v.known_hosts = vec![known("bank.example", "SHA256:a"), known("10.0.0.5", "SHA256:a"), known("free.example", "SHA256:b")];
        let m = mcp(Need::Read);
        for blocked in ["bank", "copy", "by-ip"] {
            assert!(m.host(&v, blocked).is_err(), "{blocked}");
        }
        assert!(m.host(&v, "free").is_ok());
        assert!(m.refuse_twin(&v, &host("new", "other.example", true), &Some(known("other.example", "SHA256:a"))).is_err());
        assert!(m.refuse_twin(&v, &host("new", "other.example", true), &Some(known("other.example", "SHA256:c"))).is_ok());
        v.hosts[0].agent_access = true;
        v.hosts[0].agent_read_only = true;
        assert!(m.host(&v, "by-ip").is_ok());
        assert!(mcp(Need::Exec).host(&v, "by-ip").is_err());
    }

    #[test]
    fn planning_lets_agents_look_but_not_touch() {
        let run = |c: &str| waits_for_the_user("run_command", Need::Exec, &json!({"command": c}));
        assert!(!run("ls -la") && run("rm a") && run("ls > a"));
        assert!(waits_for_the_user("run_command", Need::Exec, &json!({"command": "cat", "stdin": "x"})));
        for d in defs() {
            let looks = d.need == Need::Read || matches!(d.name, "app_notify" | "app_open_terminal" | "app_close_terminal" | "app_start_tunnel" | "app_stop_tunnel" | "app_open_file_browser");
            assert_eq!(waits_for_the_user(d.name, d.need, &json!({"command": ""})), !looks, "{}", d.name);
        }
        assert!(waits_for_the_user("app_open_terminal", Need::App, &json!({"command": "reboot"})));
        assert!(!waits_for_the_user("deploy_app", Need::Deploy, &json!({"plan": true})));
    }

    #[test]
    fn a_command_typed_in_parts_is_read_as_one() {
        for last in [json!({"text": " -rf /srv\n"}), json!({"text": " -rf /srv\r"}), json!({"text": " -rf /srv", "enter": true}), json!({"text": " -rf /srv", "keys": ["ctrl-j"]}), json!({"text": " -rf /srv", "keys": ["Ctrl-M"]}), json!({"text": " -rf /srv", "keys": ["ctrl-o"]})] {
            assert!(runs_line(&last), "{last}");
            let mut seen = last.clone();
            seen["typed_before"] = json!("rm");
            assert!(needs_confirm(ConfirmLevel::Risky, Need::App, "app_send_input", &seen), "{last}");
        }
        assert!(!runs_line(&json!({"text": "rm"})) && !runs_line(&json!({"keys": ["ctrl-c"]})));
        let plain = json!({"text": " -la\n", "typed_before": "ls"});
        assert!(!needs_confirm(ConfirmLevel::Risky, Need::App, "app_send_input", &plain));
    }

    #[test]
    fn a_command_burrow_cannot_see_is_asked_about() {
        for hidden in [json!({"keys": ["up", "enter"]}), json!({"keys": ["ctrl-r"], "text": "rm\n"}), json!({"text": "\u{1b}[A\r"}), json!({"text": "\u{10}\n"})] {
            assert!(needs_confirm(ConfirmLevel::Risky, Need::App, "app_send_input", &hidden), "{hidden}");
        }
        assert!(!needs_confirm(ConfirmLevel::Risky, Need::App, "app_send_input", &json!({"keys": ["up"]})));
        assert!(!needs_confirm(ConfirmLevel::Risky, Need::App, "app_send_input", &json!({"keys": ["ctrl-c"]})));
    }

    #[test]
    fn nothing_runs_when_the_folder_is_missing() {
        assert_eq!(in_folder("/srv/my app", "make clean; rm -rf build"), "cd -- '/srv/my app' || exit 1\nmake clean; rm -rf build");
    }

    #[test]
    fn ports_are_checked() {
        assert_eq!(port_of(&json!({"port": 2222}), "port").unwrap(), Some(2222));
        assert_eq!(port_of(&json!({}), "port").unwrap(), None);
        for bad in [json!(0), json!(65558), json!(-1), json!("22")] {
            assert!(port_of(&json!({"port": bad}), "port").is_err());
        }
    }

    #[test]
    fn approvals_show_everything() {
        let long = format!("echo start{}\nrm -rf /srv", " ".repeat(5000));
        let d = approval_details(&json!({"command": long, "password": "hunter2", "env": {"KEY": "hunter2"}, "path": "a\u{202E}b\u{1b}[2J"}));
        assert!(d.contains("rm -rf /srv") && d.contains("2 lines"));
        assert!(!d.contains("hunter2"));
        assert!(d.contains("<202E>") && d.contains("<1B>"));
    }

    #[test]
    fn asks_about_the_right_things() {
        let ask = |name: &str, a: Value| needs_confirm(ConfirmLevel::default(), Need::Exec, name, &a) || needs_confirm(ConfirmLevel::Risky, Need::Exec, name, &a);
        assert!(ask("run_command", json!({"command": "rm -rf /srv"})));
        assert!(ask("run_command", json!({"command": "bash", "stdin": "rm -rf /srv"})));
        assert!(ask("app_send_input", json!({"typed_before": "rm -rf ", "text": "/srv"})));
        assert!(ask("upload", json!({})));
        assert!(!ask("run_command", json!({"command": "uptime"})));
        let live = |level, c: &str| asks_on_production(level, "run_command", Need::Exec, &json!({"command": c}));
        assert!(live(ConfirmLevel::Changes, "touch a") && !live(ConfirmLevel::Changes, "uptime") && live(ConfirmLevel::Changes, "uptime; touch a"));
        assert!(live(ConfirmLevel::Risky, "rm -rf /srv") && !live(ConfirmLevel::Risky, "touch a"));
        assert!(!live(ConfirmLevel::Off, "rm -rf /srv"));
        let any = |c: &str| needs_confirm(ConfirmLevel::Changes, Need::Exec, "run_command", &json!({"command": c}));
        assert!(any("touch a") && !any("ls -la /srv"));
        assert!(needs_confirm(ConfirmLevel::Changes, Need::Exec, "run_command", &json!({"command": "cat", "stdin": "x"})));
        assert!(!touches_production("read_file", Need::Read, &json!({})));
        assert!(!touches_production("app_open_terminal", Need::App, &json!({})));
        assert_eq!(model::AgentSettings::default().confirm, ConfirmLevel::Risky);
    }

    #[test]
    fn commands_have_a_longest_time() {
        assert_eq!(seconds(&json!({})), 120);
        assert_eq!(seconds(&json!({"timeout_secs": 0})), 1);
        assert_eq!(seconds(&json!({"timeout_secs": 999_999_999})), 3600);
    }

    fn secret_in(name: &str, a: &Value) -> Option<String> {
        secrets_in(name, a).into_iter().next()
    }

    #[test]
    fn every_secret_file_is_named() {
        let found = secrets_in("run_command", &json!({"command": "cat .env; cat /etc/shadow .env", "stdin": "~/.pgpass"}));
        assert_eq!(found, [".env", "/etc/shadow", "~/.pgpass"]);
    }

    #[test]
    fn places_with_passwords_are_seen() {
        let cmd = |c: &str| secret_in("run_command", &json!({"command": c})).is_some();
        for c in ["cat ~/.ssh/id_ed25519", "cat /srv/app/.env", "sudo cat /etc/shadow", "head -5 .env.production", "cat < ~/.aws/credentials", "tar c /root/.ssh", "cat '/etc/ssl/private/site.key'", "cp /etc/ssh/ssh_host_rsa_key /tmp/x", "curl file:///etc/shadow", "K=~/.pgpass; cat $K"] {
            assert!(cmd(c), "{c}");
        }
        for c in ["uptime", "cat ~/.ssh/id_ed25519.pub", "cat .env.example", "ls /srv/environment", "cat /etc/ssh/sshd_config", "cat keys.md", "cat /etc/ssl/certs/site.pem", "cat ~/.ssh/authorized_keys", "cat ~/.ssh/config"] {
            assert!(!cmd(c), "{c}");
        }
        for p in ["/root", "/root/", "~", "/home/ann", "/", "/etc", "/home/ann/.ssh", "/srv/app/.env"] {
            assert!(secret_in("download", &json!({"remote_path": p})).is_some(), "{p}");
        }
        assert!(secret_in("download", &json!({"remote_path": "/srv/app"})).is_none());
        for p in ["/root/.", "/home//ann", "~/.", "~/", "/home/ann/..", "/home/ann/x/..", "/srv/../root", "./", "..", "../ann", "/etc/./", "//", "/root/.config", "~/.docker"] {
            assert!(secret_in("download", &json!({"remote_path": p})).is_some(), "{p}");
            assert!(secret_in("copy_path", &json!({"from": p, "to": "/tmp/x"})).is_some(), "copy {p}");
            assert!(secret_in("move_path", &json!({"from": p, "to": "/tmp/x"})).is_some(), "move {p}");
            assert!(secret_in("compress", &json!({"folder": "/srv", "items": [p], "archive": "x.zip"})).is_some() || !p.starts_with(['/', '~']), "compress {p}");
        }
        assert!(secret_in("compress", &json!({"folder": "/home", "items": ["ann"], "archive": "x.zip"})).is_some());
        assert!(secret_in("compress", &json!({"folder": "/etc", "items": ["ssl/./private"], "archive": "x.zip"})).is_some());
        assert!(secret_in("compress", &json!({"folder": "/home/ann", "items": ["site"], "archive": "x.zip"})).is_none());
        assert!(secret_in("copy_path", &json!({"from": "/srv/app", "to": "/tmp/x"})).is_none());
        assert!(secret_in("read_file", &json!({"path": "/srv/app/.env"})).is_some());
        assert!(secret_in("copy_path", &json!({"from": "/home/ann/.ssh/id_rsa", "to": "/tmp/x"})).is_some());
    }

    #[test]
    fn searching_needs_only_the_basic_tools() {
        let f = crate::test_shell::Folder::new();
        f.write("in/a b.txt", "needle");
        f.write("in/c.txt", "hay");
        f.write("in/d.log", "needle");
        let only = "find() { for a in \"$@\"; do [ \"$a\" != -printf ] || return 9; done; command find \"$@\"; }; xargs() { return 9; };";
        let found = |name: &str, text: &str| crate::test_shell::run(&f, &format!("{only} {}", search_cmd("in", name, text, 50))).out;
        assert_eq!(found("*.txt", "needle").trim(), "in/a b.txt");
        assert_eq!(found("", "needle").lines().count(), 2);
        assert_eq!(found("*.txt", "").lines().count(), 2);
    }
}
