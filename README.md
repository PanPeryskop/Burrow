# Burrow

Burrow is a desktop app for working with your servers over SSH. Save your servers once, then open a terminal, browse files, start a tunnel or deploy an app with one click. It also lets AI assistants like Claude or Codex work on your servers for you, with permissions you control.

## What you can do

- **Terminals.** Open as many server terminals as you like in tabs, or split one tab into two side by side (Ctrl+Shift+D). Pick a color theme and font size, scroll back through output, and type into all open terminals at once when you need to.
- **Files.** Browse your computer and a server side by side. Drag and drop to copy, edit text files in place, zip and unzip, change permissions. Whole folders travel as one compressed stream, so thousands of small files go over in seconds; single files go several at a time and pick up where they stopped if the connection drops.
- **Agent chat.** Run Claude Code or Codex in a tab inside Burrow, in the folder you choose. It gets Burrow's tools automatically, and a side panel shows every action it takes on your servers.
- **Apps.** Deploy a project folder to a server in one click. Burrow recognizes Node.js, Python, static sites and Docker projects, installs dependencies, keeps the app running, keeps older versions and rolls back automatically if a new version doesn't start. Add a domain and it gets HTTPS on its own.
- **Monitor.** See load, memory and disk of all your servers on one screen.
- **Tunnels.** Reach a database or web panel on a server as if it ran on your computer, or route your traffic through a server with a SOCKS proxy. Tunnels can start automatically with the app.
- **Jump hosts.** Reach servers that are only accessible through another server.
- **Keys.** Create SSH keys and install them on a server in one step, so you can log in without a password.
- **Snippets.** Save commands you use often and run them on one server or many at once.
- **Quick connect.** Press Ctrl+K and type `user@server` to connect without saving anything.
- **Safety.** Burrow remembers each server's identity and warns you if it ever changes. Your saved data is encrypted on disk, and backups can be exported to a single password-protected file.

## Install

Download the installer for your system from the [Releases](../../releases) page:

- **Windows:** `burrow_x.y.z_x64-setup.exe`. No admin rights needed. It adds Burrow to the Start menu and, if you tick the box at the end, to your desktop.
- **macOS:** the `.dmg` file. Open it and drag Burrow to Applications.
- **Linux:** the `.AppImage` (make it executable and run it) or the `.deb` package.

Burrow checks for new versions when it starts and shows an **Update** button when one is out. On Windows it installs the update and restarts by itself, but only after checking that the installer is signed with the Burrow release key. You can turn this off in Settings.

## Getting started

1. Click **New host**, enter the server address, your username and a password or key, and save.
2. Click the host to open a terminal, or right-click it for files and more.
3. Use the sidebar for apps, monitoring, keys, tunnels, snippets and settings.

## Deploy an app

1. Open **Apps** and click **New app**.
2. Pick the server and your project folder, set the port your app listens on, and optionally a domain.
3. Click **Save and deploy**. The log shows every step as it happens.

If the server is missing something (for example Node.js or Caddy), click **Prepare server** and Burrow installs it. This works on Debian and Ubuntu and needs administrator rights on the server. Files like `.git`, `node_modules` and `.env` are never uploaded, nor anything listed in your `.gitignore` or a `.burrowignore` file. Environment variables you enter are kept in Burrow and written to the server privately.

## Let an AI assistant use your servers

Burrow includes an MCP server, the standard way AI apps connect to tools. Once connected, you can ask your assistant things like "check disk space on all production servers" or "deploy this project to my VPS on port 3000", and it does the work through Burrow.

1. Open **AI Agents (MCP)** in the sidebar.
2. Click **Connect** next to your app: Claude Code, Claude Desktop, Codex, Cursor, Windsurf or Antigravity (agy). Burrow updates that app's settings for you and keeps a backup of the old file.
3. Restart the AI app.

You decide what assistants may do: run commands, change files, deploy apps, edit your saved hosts, control terminals in the app, or see passwords (off by default). Each server can be blocked, read only or fully open to agents. Turn on **Ask me first** and Burrow shows risky actions (or every change) and waits for your Allow or Deny. Every action an assistant takes is listed under the bell icon at the top right.

For other MCP apps, see `mcp/claude_desktop_config.example.json`. The `skill/burrow` folder contains a guide that teaches Claude how to work with Burrow well; copy it to `~/.claude/skills/burrow/`.

## Your data

Everything you save lives in one file on your computer (`%APPDATA%\Burrow\vault.json` on Windows). On Windows it is encrypted with your Windows account, so the file is useless to anyone who copies it. On macOS and Linux only your user account can read it. Burrow itself sends nothing anywhere except your SSH connections and the update check. If you connect an AI assistant, whatever it reads through Burrow goes to that assistant's provider. Use **Settings > Backup** to export an encrypted copy you can move to another computer.

## Building from source

You need [Rust](https://rustup.rs). Run `cargo build --release`; the app ends up in `target/release`.

Fonts: Inter and JetBrains Mono, both under the SIL Open Font License (see `assets/fonts`).
