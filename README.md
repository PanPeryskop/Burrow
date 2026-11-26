# Burrow

Burrow is a desktop app for working with your servers over SSH. Save your servers once, then open a terminal, browse files or start a tunnel with one click. It also lets AI assistants like Claude or Codex work on your servers for you, with permissions you control.

## What you can do

- **Terminals.** Open as many server terminals as you like in tabs. Pick a color theme and font size, scroll back through output, and type into all open terminals at once when you need to.
- **Files.** Browse your computer and a server side by side. Drag and drop to copy, edit text files in place, zip and unzip, change permissions.
- **Tunnels.** Reach a database or web panel on a server as if it ran on your computer, or route your traffic through a server with a SOCKS proxy. Tunnels can start automatically with the app.
- **Keys.** Create SSH keys and install them on a server in one step, so you can log in without a password.
- **Snippets.** Save commands you use often and run them on one server or many at once.
- **Quick connect.** Press Ctrl+K and type `user@server` to connect without saving anything.
- **Safety.** Burrow remembers each server's identity and warns you if it ever changes. Backups of everything you saved can be exported to a single password-protected file.

## Install

Download the installer for your system from the [Releases](../../releases) page:

- **Windows:** `burrow_x.y.z_x64-setup.exe`. No admin rights needed. It adds Burrow to the Start menu and, if you tick the box at the end, to your desktop.
- **macOS:** the `.dmg` file. Open it and drag Burrow to Applications.
- **Linux:** the `.AppImage` (make it executable and run it) or the `.deb` package.

To uninstall on Windows, use Settings > Apps, like any other program.

## Getting started

1. Click **New host**, enter the server address, your username and a password or key, and save.
2. Click the host to open a terminal, or right-click it for files and more.
3. Use the sidebar for keys, tunnels, snippets and settings.

## Let an AI assistant use your servers

Burrow includes an MCP server, the standard way AI apps connect to tools. Once connected, you can ask your assistant things like "check disk space on all production servers" or "show me the last nginx errors", and it does the work through Burrow.

1. Open **AI Agents (MCP)** in the sidebar.
2. Click **Connect** next to your app: Claude Code, Claude Desktop, Codex, Cursor, Windsurf or Gemini CLI. Burrow updates that app's settings for you and keeps a backup of the old file.
3. Restart the AI app.

You decide what assistants may do: run commands, change files, edit your saved hosts, control terminals in the app, or see passwords (off by default). You can also block specific servers. Every action an assistant takes is listed under the bell icon at the top right.

For other MCP apps, see `mcp/claude_desktop_config.example.json`. The `skill/burrow` folder contains a guide that teaches Claude how to work with Burrow well; copy it to `~/.claude/skills/burrow/`.

## Your data

Everything you save lives in one file on your computer (`%APPDATA%\Burrow\vault.json` on Windows). Burrow itself sends nothing anywhere except your SSH connections. If you connect an AI assistant, whatever it reads through Burrow goes to that assistant's provider. The file is not encrypted yet, so keep your computer account protected and prefer SSH keys with a passphrase. Use **Settings > Backup** to export an encrypted copy.

## Building from source

You need [Rust](https://rustup.rs).

```
cargo build --release
```

To build the installer for your system:

```
cargo install cargo-packager --locked
cargo packager --release
```

The installer ends up in `dist/`. Pushing a version tag such as `v0.1.0` to GitHub builds installers for Windows, macOS and Linux and attaches them to a release.

Fonts: Inter and JetBrains Mono, both under the SIL Open Font License (see `assets/fonts`).
