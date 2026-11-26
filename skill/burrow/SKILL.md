---
name: burrow
description: Work on the user's SSH servers through the Burrow MCP server. Use when the user asks to run commands on a server, check server health, read/edit/upload/download remote files, manage saved hosts, keys, snippets or tunnels, or work in a visible terminal tab in the Burrow app.
---

# Burrow

Burrow is the user's SSH client. Its MCP server (`burrow --mcp`) exposes their saved hosts, keys, snippets and tunnels, plus the terminal tabs open in the app window. All tools are prefixed by the client, e.g. `mcp__burrow__run_command`.

## Start here

1. `list_hosts` to see what exists. Refer to hosts by label, address or id exactly as listed.
2. If the user names a server loosely ("the db box"), match it against labels, groups and tags from `list_hosts`. Ask if more than one fits.
3. `test_connection` before a long task on a host you have not used yet in this conversation.

## Pick the right tool

| Goal | Tool |
|---|---|
| One-off command, need output | `run_command` (no TTY, returns stdout, stderr, exit code) |
| Same command on many servers | `run_command_on_many` with `hosts` or `group` |
| Quick health check | `server_overview` |
| Read a file | `read_file` (use `max_bytes` for big logs) |
| Write or append a file | `write_file` |
| Browse folders | `list_directory`, `file_info`, `search_files` |
| Move data to or from this PC | `upload`, `download` |
| Interactive program, or the user wants to watch | `app_open_terminal`, then `app_run_in_terminal` / `app_send_input` |
| Saved commands | `list_snippets`, `run_snippet`, `save_snippet` |
| Passwordless login | `generate_key`, then `install_key_on_host` |
| Tunnels | `save_port_forward`, then `app_start_tunnel` |

`app_*` tools need the Burrow window open. Check with `app_status`; if it is closed, use the non-app tools or ask the user to open it.

## Working in a visible terminal

- `app_open_terminal` returns a `session_id` and the first screen. Reuse that tab instead of opening new ones.
- `app_run_in_terminal` types a line and waits until output goes quiet. For long jobs raise `timeout_secs`, and if it returns `finished: false`, poll with `app_read_terminal`.
- For prompts, pagers and editors use `app_send_input` with `keys` (`enter`, `ctrl-c`, `q`, `escape`, arrows). Always leave programs like `less`, `top` or `vim` before moving on.

## Rules

- Permissions are set by the user on the app's AI Agents page. If a tool returns "Not allowed" or "blocked", stop and tell the user which permission is needed. Never try to work around it with another tool.
- Hosts with agent access turned off are off limits, including terminal tabs the user opened on them.
- Ask before anything destructive or hard to undo: `delete_path`, `delete_host`, `delete_key`, overwriting files with `write_file`, restarting services, package upgrades, `rm`, `reboot`, firewall changes.
- Prefer read-only checks first (`server_overview`, `read_file`, `systemctl status`) and show the user what you found before changing things.
- Passwords and private keys are hidden unless the user allows secrets. Do not ask the user to paste passwords into chat; suggest a key (`generate_key` + `install_key_on_host`) instead.
- Use `app_notify` sparingly, for a short heads-up when a long task finishes.
- Keep commands non-interactive in `run_command` (`-y`, `--no-pager`, `DEBIAN_FRONTEND=noninteractive`), since there is no TTY.

## Examples

- "Is disk filling up on production?" `run_command_on_many` with `group: "Production"`, `command: "df -h -x tmpfs -x devtmpfs"`, then summarize per host.
- "Tail nginx errors on web" `run_command` with `command: "tail -n 100 /var/log/nginx/error.log"`.
- "Open a shell on staging and update it" `app_open_terminal`, then `app_run_in_terminal` with `sudo apt update`, show the result, and ask before `apt upgrade`.
