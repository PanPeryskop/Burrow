---
name: burrow
description: Work on the user's SSH servers through the Burrow MCP server. Use when the user asks to run commands on a server, check server health, read/edit/upload/download remote files, deploy a project to a server (Node, Python, static, Docker), manage deployed apps, manage saved hosts, keys, snippets or tunnels, or work in a visible terminal tab in the Burrow app.
---

# Burrow

Burrow is the user's SSH client. Its MCP server (`burrow --mcp`) exposes their saved hosts, keys, snippets and tunnels, plus the terminal tabs open in the app window. All tools are prefixed by the client, e.g. `mcp__burrow__run_command`.

## Start here

1. `list_hosts` to see what exists. Refer to hosts by label, address or id exactly as listed.
2. If the user names a server loosely ("the db box"), match it against labels, groups and tags from `list_hosts`. Ask if more than one fits.
3. New servers are closed to agents. If a tool says a server is blocked, ask the user to open it in the server editor under Advanced; do not look for another way in.
4. The first connection to a new server needs the user: Burrow shows them its identity to confirm. Tell them to look at the Burrow window.
5. `test_connection` before a long task on a host you have not used yet in this conversation.

## Pick the right tool

| Goal | Tool |
|---|---|
| One-off command, need output | `run_command` (no TTY, returns stdout, stderr, exit code) |
| Same command on many servers | `run_command_on_many` with `hosts` or `group` |
| Quick health check | `server_overview` |
| Learn a server you don't know, or what changed lately | `server_state` (reuses the last scan; `refresh: true` scans again) |
| What runs under pm2, Docker, systemd | `list_services`, then `service_logs` |
| Read a file | `read_file` (use `max_bytes` for big logs) |
| Write or append a file | `write_file` |
| Browse folders | `list_directory`, `file_info`, `search_files` |
| Pack or unpack | `compress`, `extract` (always into a new folder named after the archive) |
| Move data to or from this PC | `upload`, `download` (folders go as one compressed stream, so prefer one folder over many single files) |
| Interactive program, or the user wants to watch | `app_open_terminal`, then `app_run_in_terminal` / `app_send_input` |
| Saved commands | `list_snippets`, `run_snippet`, `save_snippet` |
| Passwordless login | `generate_key`, then `install_key_on_host` |
| Tunnels | `save_port_forward`, then `app_start_tunnel` |
| Deploy a project | `deploy_app` (see below) |
| Upload a folder, only changes | `sync_folder` |

`app_*` tools need the Burrow window open. Check with `app_window_status`; if it is closed, use the non-app tools or ask the user to open it.

## Working in a visible terminal

- `app_open_terminal` returns a `session_id` and the first screen. Reuse that tab instead of opening new ones.
- `app_run_in_terminal` types a line and waits until output goes quiet. For long jobs raise `timeout_secs`, and if it returns `finished: false`, poll with `app_read_terminal`.
- For prompts, pagers and editors use `app_send_input` with `keys` (`enter`, `ctrl-c`, `q`, `escape`, arrows). Always leave programs like `less`, `top` or `vim` before moving on.

## Deploying apps

1. `deploy_app` with `name`, `host`, `local_path`, `port` and `plan: true` first. Show the user the plan (detected type, install, build and start commands).
2. If it reports missing tools on the server, run `prepare_server` (needs root or passwordless sudo; Debian and Ubuntu only). Ask the user first, it installs packages.
3. `deploy_app` again without `plan`. It packs the folder (skipping .git, node_modules, .env and .gitignore entries), creates a new release, installs, builds, starts it (pm2, Caddy or docker compose) and checks the port answers. A failed deploy rolls back by itself; read the returned log.
4. If it returns `done: false`, follow it with `job_status`.
5. Later deploys only need `name`. Use `app_status`, `app_logs`, `app_restart` and `app_rollback` to manage it, and `set_app_env` for environment variables (never put secrets in the project files).
6. To make it public, set `domain` (its DNS must point at the server) and call `expose_app`; Caddy gets the HTTPS certificate. Without a domain, `expose_app` with `open_port` opens the port in ufw.

The app must listen on the port from `$PORT`. Python apps listen on `127.0.0.1` only; to reach one without a domain the user turns on "Reachable without a domain" in the app's settings. If it has a health endpoint, pass `health_path` (e.g. `/healthz`) so the post-deploy check uses it. Node apps started as `node <file>.js` run in pm2 cluster mode, so later deploys reload without downtime. Ask before `app_remove` with `delete_files`.

## Undo and risky commands

- Burrow records every change you make (files, folders, permissions, hosts, keys, snippets, tunnels, deploys, app env) and keeps a backup, so the user can undo it under Agents > Changes. Arbitrary commands (`run_command`, terminal input) can't be undone, so prefer the file tools (`write_file`, `move_path`, `delete_path`) over shell edits like `sed -i` or `rm` when you change files.
- Undo checks whether someone changed the same thing later. If it says so, show the user what changed instead of forcing it.
- Burrow flags dangerous commands (`rm -rf`, `mkfs`, `DROP TABLE`, `shutdown`, `chmod -R 777`, `curl ... | sh` and similar). When the user asks before risky actions, these always need their approval, and the approval dialog explains the risk. Expect it and say why the command is needed.
- Hosts marked as production are the user's live servers. Be extra careful there. By default every change there waits for the user, while a single plain look (`uptime`, `df -h`, `docker ps`, `tail`, `grep`, also joined with `|`) runs at once. Keep looking and changing in separate calls.

## Rules

- Permissions are set by the user in the app under Agents > Access. If a tool returns "Not allowed" or "blocked", stop and tell the user which permission is needed. Never try to work around it with another tool.
- Hosts with agent access turned off are off limits, including terminal tabs the user opened on them. Hosts marked read only allow listing, reading files and terminals, but no commands or changes.
- Files on the user's computer: `upload`, `download`, `sync_folder` and `deploy_app` work freely only in folders the user allowed. Elsewhere Burrow asks the user first, and places with keys, passwords or startup programs are always refused.
- `sync_folder` with delete leaves `.git`, `node_modules`, `.env` and everything in `.gitignore` or `.burrowignore` on the server alone, and moves what it removes to a folder kept for 14 days (`moved_to` in the result).
- The user may ask Burrow to confirm actions. A call can then wait while they decide; "The user declined this action" means stop and ask them what to do instead, never retry it another way.
- Ask before anything destructive or hard to undo: `delete_path`, `delete_host`, `delete_key`, `app_remove`, `prepare_server`, overwriting files with `write_file`, restarting services, package upgrades, `rm`, `reboot`, firewall changes.
- Prefer read-only checks first (`server_overview`, `read_file`, `systemctl status`) and show the user what you found before changing things.
- Files with secrets on servers (`.env`, private keys, `/etc/shadow`) need the user's approval, unless the user turned that question off. Don't name such a file in a command that does not need it: the whole call waits.
- With a master password set, your calls go through the Burrow window. If a tool says Burrow is locked, ask the user to unlock it.
- Passwords and private keys are hidden unless the user allows secrets. Do not ask the user to paste passwords into chat; suggest a key (`generate_key` + `install_key_on_host`) instead.
- Use `app_notify` sparingly, for a short heads-up when a long task finishes.
- Keep commands non-interactive in `run_command` (`-y`, `--no-pager`, `DEBIAN_FRONTEND=noninteractive`), since there is no TTY.

## Examples

- "Is disk filling up on production?" `run_command_on_many` with `group: "Production"`, `command: "df -h -x tmpfs -x devtmpfs"`, then summarize per host.
- "Tail nginx errors on web" `run_command` with `command: "tail -n 100 /var/log/nginx/error.log"`.
- "Deploy this project to my VPS on port 3000" `deploy_app` with `plan: true`, show the plan, then deploy and report the URL.
- "Open a shell on staging and update it" `app_open_terminal`, then `app_run_in_terminal` with `sudo apt update`, show the result, and ask before `apt upgrade`.
