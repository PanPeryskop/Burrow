# Burrow

Burrow is a desktop app for working with your servers over SSH. Save your servers once, then open a terminal, browse files, start a tunnel or deploy an app with one click. It also lets AI assistants like Claude or Codex work on your servers for you, with permissions you control.

## What you can do

- **Terminals.** Open as many server terminals as you like in tabs, or split one tab into two side by side (Ctrl+Shift+D). Pick a color theme, font size, line spacing and cursor style, scroll back through output, and type into all open terminals at once when you need to: Burrow lists them first and shows a banner while it is on. The mouse works in programs like htop, tmux and vim.
- **Persistent terminals.** Open a terminal that keeps running on the server in tmux: a dropped connection, sleep or closing Burrow doesn't stop your build or `htop`. Reattach from the server's menu > Persistent terminals, or make every terminal persistent in Settings. Nothing to install besides tmux, which most servers already have.
- **Risky command warnings.** Mark a server as production and Burrow holds Enter on commands like `rm -rf`, `DROP TABLE`, `shutdown` or `chmod -R 777`, explains what could go wrong and waits for you. Production tabs are marked in red. You can turn the warnings on for every server, or off, in Settings.
- **AI helper in the terminal.** Select an error and right-click > Explain with AI, or press Ctrl+Shift+Space and describe what you want ("find files over 1 GB in /var"). You get a plain explanation and a command you can insert with one click. It uses Claude Code or Codex installed on your computer, with no tools, so it can only answer, never run anything. Text that looks like passwords, tokens or private keys is hidden before it is sent.
- **Files.** Browse your computer and a server side by side. Drag and drop to copy, edit text files in place (Burrow warns you if the file changed on the server in the meantime), or right-click > Open in VS Code (or Cursor, Zed and others, picked in Settings): every save goes straight back to the server. Zip and unzip, change permissions. Whole folders travel as one compressed stream, so thousands of small files go over in seconds; single files go several at a time and pick up where they stopped if the connection drops. Files you delete on your computer go to the Recycle Bin or Trash.
- **Agent chat.** Run Claude Code or Codex in a tab inside Burrow, in the folder you choose. It gets Burrow's tools automatically, and a side panel shows every action it takes on your servers.
- **Apps.** Deploy a project folder to a server in one click. Burrow recognizes Node.js, Python, static sites and Docker projects, installs dependencies, keeps the app running, keeps older versions and rolls back automatically if a new version doesn't start. Add a domain and it gets HTTPS on its own.
- **Monitoring.** See load, memory and disk of all your servers on one screen, and the HTTPS certificates of your domains, with a warning 14 days before one expires.
- **Services.** See what pm2, Docker and systemd run on a server, with CPU, memory, restarts and failed services first. Restart, stop or start them, and read their logs in a panel you can resize. The Running tab next to a terminal shows the same for that server at a glance. Click **Forward** next to a pm2 app or container and it opens on your computer at `localhost`, through SSH, right in your browser; Burrow finds the port it listens on and can set it up again every time it starts.
- **Server state.** One click reads a server's services, open ports, scheduled tasks, users, packages, certificates and disks. Scan again later and Burrow shows exactly what changed in between, like a new port or an upgraded package.
- **Tunnels.** Reach a database or web panel on a server as if it ran on your computer, or route your traffic through a server with a SOCKS proxy. Tunnels can start automatically with the app.
- **Jump hosts.** Reach servers that are only accessible through another server.
- **Two-step logins.** Servers that ask for a code or a push confirmation work: Burrow shows you the question.
- **Keys.** Create SSH keys and install them on a server in one step, so you can log in without a password.
- **Snippets.** Save commands you use often and run them on one server or many at once. Servers that print the same output are grouped, and the odd ones out show their difference. Snippets can ask for values with `{{name}}` and stop at the first error.
- **Quick connect.** Press Ctrl+K (Ctrl+Shift+K in a terminal) and type `user@server` to connect without saving anything. The search also finds pages, snippets, commands you ran, tunnels, apps and server tools.
- **Security check.** See how each server is protected (password logins, root logins, firewall, fail2ban, automatic updates, waiting updates) and fix each with a click. Burrow logs in again after every SSH or firewall change and puts the old setting back if it can't. See who can log in with which key, remove unknown keys, replace a key on every server at once, and update all servers one by one, production last.
- **Backups.** Back up PostgreSQL and MySQL databases (also in Docker) and folders to your computer, by hand or on a schedule, keep the newest copies and restore with one click. Each copy is checked after it is made, and Burrow takes a safety copy before it restores. Backup files are not encrypted, so pick a folder only you can open.
- **Alerts.** Get a system notification when a server stops answering, a disk fills up, a service or container fails, a site returns errors or a certificate is about to expire. Burrow keeps watching from the taskbar when you close the window.
- **Server tools.** See what fills a disk and clean it up, read and edit cron jobs in plain words with their next run, open a database in psql or on your computer through a tunnel, and wake a computer with Wake-on-LAN. When a connection fails, Burrow tells you what is likely wrong and how to fix it.
- **Terminal extras.** Search with Ctrl+Shift+F, Ctrl+click links, open a server's `localhost` page on your computer, open files in the terminal's folder, drop files on the terminal to upload them, search the commands you ran on each server, and keep notes with clickable commands.
- **Look.** Four app themes (including a light one), any accent color, and an interface size slider.
- **Safety.** Burrow asks you to confirm a new server's identity before it sends any password, and warns you if the identity ever changes. Deleting things, closing a busy tab and running a command on many servers ask first. Your saved data is encrypted on disk (see [Your data](#your-data)).
- **Move to another computer.** Export everything (servers, passwords, keys, snippets, tunnels, apps, backup plans, settings, history, server scans, agent changes) into one compressed `.burrow` file locked with a password. Double-click it on the other computer, see what's inside, and add it to what's there or replace it.
- **Sync between your computers.** Turn on sync in Settings on two computers with the same sync password, and they find each other on your network and keep servers, passwords, keys, snippets, tunnels, apps, backup plans and settings the same. Sync both ways, only receive newer data, or only send yours; on demand or when Burrow starts. Edits and deletions travel too. Data goes straight between your computers, encrypted, never through the internet. A computer behind a second router finds your main network by itself, or you can add an address or network.

## Install

Download the latest version for your system:

| System | Download |
|---|---|
| Windows (most PCs) | [Burrow for Windows x64](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-windows-x64.exe) |
| Windows on ARM (Surface Pro X, Snapdragon laptops) | [Burrow for Windows ARM64](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-windows-arm64.exe) |
| macOS (Apple Silicon, M1 and newer) | [Burrow for macOS](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-macos-arm64.dmg) |
| Linux x86_64, any distribution | [Burrow AppImage](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-linux-x86_64.AppImage) |
| Debian, Ubuntu x86_64 | [Burrow .deb](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-linux-amd64.deb) |

Older versions and checksums are on the [Releases](../../releases) page.

- **Windows:** no admin rights needed. The installer adds Burrow to the Start menu and, if you tick the box at the end, to your desktop.
- **macOS:** open the `.dmg` and drag Burrow to Applications.
- **Linux:** make the `.AppImage` executable and run it, or install the `.deb` package.

Burrow checks for new versions when it starts and shows an **Update** button when one is out. On Windows it installs the update and restarts by itself, but only after checking that the installer is signed with the Burrow release key. Updates don't add a desktop shortcut, and after an update Burrow shows what changed (also under Settings > Updates and data > What's new). You can turn update checks off in Settings.

## Getting started

1. Click **New server**, enter the server address, your username and a password or key, and save. For Tailscale SSH you need neither: your tailnet decides who may log in.
2. Click the server to open a terminal. The folder icon opens its files, and the three dots show everything else.
3. Use the sidebar for apps, monitoring, security, backups, agents and settings. Tunnels, snippets and history are tabs at the top of **Servers**, keys are under **Security**.

## Deploy an app

1. Open **Apps** and click **New app**.
2. Pick the server and your project folder, set the port your app listens on, and optionally a domain.
3. Click **Save and deploy**. The log shows every step as it happens.

If the server is missing something (for example Node.js or Caddy), click **Prepare server** and Burrow installs it. It tells you first what it will install, because the official Node.js and Docker setup scripts run as root. This works on Debian and Ubuntu and needs administrator rights on the server. Files like `.git`, `node_modules` and `.env` are never uploaded, nor anything listed in your `.gitignore` or a `.burrowignore` file. Other files that look like secrets (`.env.production`, private keys, `.npmrc` with a token) are left out too; add a line like `!.env.production` to `.burrowignore` if your app needs one. Environment variables you enter are kept in Burrow and written to the server privately.

## Let an AI assistant use your servers

Burrow includes an MCP server, the standard way AI apps connect to tools. Once connected, you can ask your assistant things like "check disk space on all production servers" or "deploy this project to my VPS on port 3000", and it does the work through Burrow.

1. Open **Agents > Access**.
2. Click **Connect** next to your app: Claude Code, Claude Desktop, Codex, Cursor, Windsurf or Antigravity (agy). Burrow updates that app's settings for you and keeps a backup of the old file.
3. Restart the AI app.

You decide what assistants may do: run commands, change files, deploy apps, edit your saved servers, control terminals in the app, or see passwords (off by default). Each server can be blocked, read only or fully open to agents. Under **Ask me first** pick when Burrow stops an assistant and waits for your Allow or Deny: before risky actions (the default on new installs), before every change, or never. Assistants can read and write files on your own computer only in folders you allow, in your downloads and temporary files, and in the folders of your apps; for other places Burrow asks, and folders with keys, passwords or startup programs are always off limits. Commands that look dangerous always count as risky, and the dialog says why. Every action an assistant takes is listed under the bell icon at the top right.

### Undo what an assistant changed

Before an assistant changes something through Burrow, Burrow keeps a backup. Open **Agents > Changes** to see every change, grouped by session (one per connection), with the file differences for edited files. Click **Undo** on one change or **Undo session** to roll back everything from that session, newest first. If you edited the same thing again afterwards, Burrow asks before it overwrites your edit.

What can be undone: written, uploaded, moved, copied, packed and deleted files and folders (folders up to 500 MB), permission changes, new folders, unpacked archives, keys added to `authorized_keys`, saved servers, keys, snippets and tunnels, deploys (rolled back to the previous release) and app environment variables. Arbitrary commands and typing into a terminal can't be undone and are marked that way. Backups of server files are kept on that server in `~/.cache/burrow-undo`, file contents Burrow saw are kept encrypted next to your vault, and both are removed after 14 days or when you forget the session.

For other MCP apps, see `mcp/claude_desktop_config.example.json`. The `skill/burrow` folder contains a guide that teaches Claude how to work with Burrow well; copy it to `~/.claude/skills/burrow/`.

## Your data

Everything you save lives in one file on your computer (`%APPDATA%\Burrow\vault.json` on Windows). The commands you ran in terminals are kept next to it in `commands.dat`, encrypted the same way, and backups go to the folder you pick (Documents\Burrow backups by default). The file is encrypted, so it is useless to anyone who copies it:

- **Windows:** with your Windows account (DPAPI).
- **macOS:** with a random key kept in your Keychain. After an update macOS may ask once more whether Burrow can use it.
- **Linux:** with a random key kept in your system's password store (Secret Service, such as GNOME Keyring or KWallet).
- **No password store:** Burrow asks you to choose a master password and to type it each time it starts. Nobody can recover it, so write it down. Until you type it, alerts, scheduled backups and AI agents can't use your servers.

Programs that run under your account while Burrow can open the file may read it too, so this does not replace a lock screen and up-to-date software. The key never leaves your computer: to move to another one, use a `.burrow` export or sync, not a copy of the data folder. If you come from Burrow 0.7.3 or older on macOS or Linux, the first start encrypts your data by itself. The old readable copy (`vault.before-encryption.json`) stays next to it until Burrow has opened the encrypted file on a later start, and is then deleted. Backups you made of the old data folder are still readable, so delete them.

Burrow itself sends nothing anywhere except your SSH connections, the update check (which also fetches the release notes after an update) and, if you have domains on the Monitoring page, a TLS connection to each of them twice a day to read its certificate. With alerts on, Burrow also connects to your servers and opens your apps' sites every few minutes, and shows notifications through your system. When a connection to a server fails and the server doesn't answer, Burrow briefly connects to 1.1.1.1 to tell whether your computer is offline. If you turn on sync, Burrow announces itself on your local network and exchanges your data, encrypted with the sync password, only with other Burrows that know that password. When you click **Look again** and it still finds no other Burrow, it sends a few pings that stop at your own routers to learn the networks behind them, and looks for Burrows there. If you connect an AI assistant, whatever it reads through Burrow goes to that assistant's provider. The same goes for the terminal AI helper: when you use it, the text you ask about and the last lines of that terminal go through Claude Code or Codex to their provider. Use **Settings > Sync and export** to export an encrypted `.burrow` file you can carry to another computer or keep as a backup.

## Building from source

You need [Rust](https://rustup.rs). Run `cargo build --release`; the app ends up in `target/release`.

Fonts: Inter and JetBrains Mono, both under the SIL Open Font License (see `assets/fonts`).

## License

Burrow is released under the [MIT License](LICENSE).
