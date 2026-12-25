<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/header-dark.svg"><img src="docs/images/header-light.svg" width="880" alt="Burrow"></picture>
</p>

<p align="center">
  All your servers in one window: terminals, files, tunnels, deploys, backups.<br>
  Let AI agents help too, and undo the files they change.
</p>

<p align="center">
  <a href="https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-windows-x64.exe"><img src="docs/images/download-windows.svg" height="48" alt="Download for Windows"></a>
  <a href="https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-macos-arm64.dmg"><img src="docs/images/download-macos.svg" height="48" alt="Download for macOS"></a>
  <a href="https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-linux-x86_64.AppImage"><img src="docs/images/download-linux.svg" height="48" alt="Download for Linux"></a>
  <a href="https://github.com/PanPeryskop/Burrow-Mobile/releases/latest/download/Burrow-android.apk"><img src="docs/images/download-android.svg" height="48" alt="Download for Android"></a>
</p>

<p align="center">
  <a href="https://github.com/PanPeryskop/burrow/releases/latest"><img src="https://img.shields.io/github/v/release/PanPeryskop/burrow?style=flat-square&label=release&color=555" alt="Latest release"></a>
  <a href="https://github.com/PanPeryskop/burrow/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/PanPeryskop/burrow/ci.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/PanPeryskop/burrow?style=flat-square&color=555" alt="MIT License"></a>
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#install">Install</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#deploy-an-app">Deploy</a> ·
  <a href="#know-how-your-servers-are-doing">Monitoring</a> ·
  <a href="#security-in-plain-words">Security</a> ·
  <a href="#backups-you-can-restore">Backups</a> ·
  <a href="#let-an-ai-assistant-use-your-servers">AI assistants</a> ·
  <a href="#on-your-phone">Android</a> ·
  <a href="#your-data">Your data</a>
</p>

<br>

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.webp"><img src="docs/images/hero-light.webp" alt="A server is opened from the list, its terminal is split in two and shows running apps next to a live access log"></picture>
</p>

<p align="center"><sub>Click a server, get a terminal. <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>D</kbd> splits it in two.</sub></p>

## Features

<table>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/terminal.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Terminals</b></td>
    <td>Tabs, split view, themes, search, clickable links. Type into all open terminals at once when you need to</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/persistent.svg" width="24" height="24" alt=""></td>
    <td><b>Persistent terminals</b></td>
    <td>Keep running on the server when the connection drops, the laptop sleeps or you close Burrow</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/warning.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Risky commands</b></td>
    <td><code>rm -rf</code> on a production server waits until you confirm it</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/spark.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>AI helper</b></td>
    <td>Select an error and ask what it means, or describe what you want and get the command</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/files.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Files</b></td>
    <td>Your computer and the server side by side. Drag to copy, edit in place or in VS Code</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/deploy.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Apps</b></td>
    <td>Deploy a Node.js, Python, Docker or static project in one click, with a domain and HTTPS</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/monitor.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Monitoring</b></td>
    <td>Load, memory, disk and HTTPS certificates of all your servers on one screen</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/services.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Services</b></td>
    <td>What pm2, Docker and systemd run, with logs, restart and stop</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/state.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Server state</b></td>
    <td>Scan a server twice and see exactly what changed in between</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/tunnel.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Tunnels</b></td>
    <td>Open a remote database or web panel at <code>localhost</code>, or use a server as a SOCKS proxy</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/jump.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Jump hosts</b></td>
    <td>Reach servers that are only accessible through another server</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/snippet.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Snippets</b></td>
    <td>Saved commands for one server or many at once, with the same answers grouped</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/shield.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Security</b></td>
    <td>Passwords, root login, firewall, fail2ban and updates, each with a button that fixes it</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/key.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Keys</b></td>
    <td>Create SSH keys, install them on servers and replace a key everywhere</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/backup.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Backups</b></td>
    <td>PostgreSQL, MySQL and folders, copied to your computer by hand or on a schedule</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/bell.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Alerts</b></td>
    <td>A notification when a server goes down, a disk fills up or a certificate is about to expire</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/agent.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>AI agents</b></td>
    <td>Claude, Codex, Cursor and others work on your servers, with permissions you control</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/sync.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Sync</b></td>
    <td>The same servers and keys on all your computers, sent straight over your network or through a shared folder</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/phone.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Phone</b></td>
    <td><a href="https://github.com/PanPeryskop/Burrow-Mobile">Burrow for Android</a> has the same servers, and tells you when one goes down</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/sync.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Team</b></td>
    <td>Share chosen servers through a git repository. Everyone has their own key</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/snippet.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Scenarios</b></td>
    <td>Several commands one after another, with a check after each step</td>
  </tr>
  <tr>
    <td width="48" align="center"><img src="docs/images/icons/services.svg" width="24" height="24" alt=""></td>
    <td nowrap><b>Docker and databases</b></td>
    <td>Containers, images and volumes. Tables and rows, only for reading</td>
  </tr>
</table>

Every feature in detail: [docs/features.md](docs/features.md).

## Stops you before the damage

Mark a server as production and Burrow holds Enter on commands like `rm -rf`, `DROP TABLE`, `shutdown` or `chmod -R 777`. It says what could go wrong and waits for you.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/guard-dark.webp"><img src="docs/images/guard-light.webp" alt="rm -rf is typed on a production server, Burrow explains that it deletes files with everything inside, and the command is cancelled"></picture>
</p>

## Terminals that survive a dropped connection

A persistent terminal runs on the server in tmux. Close the laptop, lose the Wi-Fi or quit Burrow, and your build keeps going. Open it again later and you are back where you left off.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/persistent-dark.svg"><img src="docs/images/persistent-light.svg" alt="The connection drops during a build. The build keeps running on the server and the terminal catches up after reconnecting"></picture>
</p>

## Files, both sides at once

Drag files between your computer and a server. Edit them in place, or open them in VS Code, Cursor or Zed: every save goes straight back to the server.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/files-dark.webp"><img src="docs/images/files-light.webp" alt="Two photos are dragged from a local project to a folder on the server and show up in the transfer list"></picture>
</p>

Search in a file, change it and save. If someone else changed it in the meantime, Burrow asks before it replaces anything.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/edit-dark.webp"><img src="docs/images/edit-light.webp" alt="server.js is opened from the server, the search finds the port, it is changed from 3000 to 8080 and saved"></picture>
</p>

Whole folders travel as one compressed stream, so thousands of small files go over in seconds.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/stream-dark.svg"><img src="docs/images/stream-light.svg" alt="Many small files are packed into one compressed stream and unpacked on the server"></picture>
</p>

## Deploy an app

Pick a project folder and click **Deploy**. Burrow uploads it, installs what it needs, builds it and checks that it answers.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/deploy-dark.webp"><img src="docs/images/deploy-light.webp" alt="The shop app is deployed to production: Burrow asks first, then uploads, installs, builds, starts the new release and checks that it answers"></picture>
</p>

If the new version doesn't start, the old one comes back by itself.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/deploy-dark.svg"><img src="docs/images/deploy-light.svg" alt="A deploy where the new version does not start: Burrow notices in the health check and goes back to the previous version"></picture>
</p>

1. Open **Apps** and click **New app**.
2. Pick the server and your project folder, set the port your app listens on, and optionally a domain.
3. Click **Save and deploy**. The log shows every step as it happens.

<details>
<summary><b>Preparing the server, and what is never uploaded</b></summary>
<br>

If the server is missing something (for example Node.js or Caddy), click **Prepare server** and Burrow installs it. It tells you first what it will install, because the official Node.js and Docker setup scripts run as root. This works on Debian and Ubuntu and needs administrator rights on the server. Files like `.git`, `node_modules` and `.env` are never uploaded, nor anything listed in your `.gitignore` or a `.burrowignore` file. Other files that look like secrets (`.env.production`, private keys, `.npmrc` with a token) are left out too; add a line like `!.env.production` to `.burrowignore` if your app needs one. Environment variables you enter are kept in Burrow and written to the server privately.

</details>

## Reach what is hidden

A tunnel opens a database or a web panel on a server as if it ran on your computer. Nothing has to be opened to the internet. Only you can use it, unless you open it to your whole network. Click the address of a running tunnel to open it in the browser, or copy it. Tunnels keep working when you close the window; you can change that in **Settings > General**.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/tunnel-dark.svg"><img src="docs/images/tunnel-light.svg" alt="An SSH tunnel: localhost on your computer leads to a database on the server, while direct attempts from the internet are refused"></picture>
</p>

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/jump-dark.svg"><img src="docs/images/jump-light.svg" width="49%" alt="A connection goes through web-1 to db-1, which is only reachable inside a private network"></picture>
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/twostep-dark.svg"><img src="docs/images/twostep-light.svg" width="49%" alt="The server asks for a verification code, the code is typed in and the connection opens"></picture>
</p>

## Look inside a database

Burrow finds PostgreSQL and MySQL on a server, also in Docker. Open a table, sort it, ask a question in SQL or save it as CSV. It only reads, so nothing can be changed by accident.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/database-dark.webp"><img src="docs/images/database-light.webp" alt="The shop database is found in Docker, the orders table is opened and sorted by total, highest first"></picture>
</p>

## Find anything with Ctrl+K

Servers, files, snippets, tunnels, apps and pages, or type `user@server` to connect without saving anything. In a terminal it is <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>K</kbd>.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/palette-dark.webp"><img src="docs/images/palette-light.webp" alt="Ctrl+K opens a search, two letters find the database server and Enter opens its terminal"></picture>
</p>

## One command, many servers

Pick the servers and run. Before anything happens you see the list, with production marked. Servers that give the same answer are grouped, so the odd one out is easy to spot.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/many-dark.webp"><img src="docs/images/many-light.webp" width="720" alt="A saved command runs on four servers. Three return the same Node.js version and staging returns an older one"></picture>
</p>

## Know how your servers are doing

Load, memory and disk of every server on one page. When a disk is almost full, Burrow shows what fills it and what you can safely get back.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/monitor-dark.webp"><img src="docs/images/monitor-light.webp" alt="Six servers load one by one. Staging is at 92 percent of its disk, unused Docker images are cleaned up and 10 GB is free again"></picture>
</p>

See what pm2, Docker and systemd run. Read the logs live, restart, stop, or open a port of the server on your computer.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/services-dark.webp"><img src="docs/images/services-light.webp" alt="The logs of an app follow new requests, the app is restarted on a production server after a question, and the containers are listed"></picture>
</p>

Scan a server today, scan it again later, and Burrow shows what changed: here a new open port, a new user and two upgraded packages.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/state-dark.webp"><img src="docs/images/state-light.webp" alt="A new scan of a server finds a new listening port, a new user and newer versions of curl and openssl"></picture>
</p>

Alerts watch in the background and tell you when a server goes down, a disk fills up or a certificate is about to expire.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/alert-dark.svg"><img src="docs/images/alert-light.svg" width="60%" alt="Disk use climbs past the limit and a notification appears"></picture>
</p>

## Security in plain words

The check says what is wrong on each server, with a button that fixes it. Servers that need attention come first.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/security-dark.webp"><img src="docs/images/security-light.webp" alt="All servers are checked at once, then the firewall and automatic updates are turned on for staging"></picture>
</p>

After an SSH or firewall change Burrow logs in again, and puts the old setting back if it can't. Keys can be replaced on every server in one go.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/safe-dark.svg"><img src="docs/images/safe-light.svg" width="49%" alt="Burrow turns a firewall on, logs in again to check, and puts the old setting back when it cannot log in"></picture>
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/rotate-dark.svg"><img src="docs/images/rotate-light.svg" width="49%" alt="A new key replaces the old one on every server, one after another"></picture>
</p>

## Backups you can restore

PostgreSQL, MySQL and folders, copied to your computer by hand or on a schedule. Every copy is checked after it is saved, and the oldest ones are removed. Before a restore Burrow first saves what is there now.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/backups-dark.webp"><img src="docs/images/backups-light.webp" alt="A database is backed up, encrypted and checked, then a copy is picked from the list and restored"></picture>
</p>

> [!NOTE]
> Backup files are not encrypted until you turn on **Encrypt new copies** on the Backups page. Scheduled backups run while Burrow is open, and catch up when it starts.

## Let an AI assistant use your servers

Ask your assistant to "check disk space on all production servers" or "deploy this project to my VPS on port 3000", and it does the work through Burrow. It stops and asks before risky actions, and you can undo the files it changed.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/agents-dark.webp"><img src="docs/images/agents-light.webp" alt="An AI agent asks to change a file on a production server, the change is allowed, its difference is shown and then undone"></picture>
</p>

Burrow includes an MCP server, the standard way AI apps connect to tools.

1. Open **Agents > Access**.
2. Click **Connect** next to your app: Claude Code, Claude Desktop, Codex, Cursor, Windsurf or Antigravity (agy). Burrow updates that app's settings for you and keeps a backup of the old file.
3. Restart the AI app.

<details>
<summary><b>What assistants may do</b></summary>
<br>

You decide what assistants may do: run commands, change files, deploy apps, edit your saved servers, control terminals in the app, or see passwords (off by default). Each server can be blocked, read only or fully open to agents, and a new server is blocked until you open it to them. Under **Ask me first** pick when Burrow stops an assistant and waits for your Allow or Deny: before risky actions (the default on new installs), before every change, or never. Two more choices sit right below: what to do on production servers (Burrow asks before every change there, plain looking like `uptime` or `docker ps` just works) and whether to ask before files with passwords such as `.env`. Turn both off too and only folders outside your list are still asked about. The list of risky commands is a help, not a wall: a script can do harm without being on it, so pick every change when you want to see everything. Assistants can read and write files on your own computer only in folders you allow. Burrow adds your downloads, temporary files, the folders of your apps and agent chats by itself, and you can remove them under **Agents > Access**. For other places Burrow asks, and folders with keys, passwords or startup programs are always off limits. Commands that look dangerous always count as risky, and the dialog says why it is asking. Every action an assistant takes is listed under the bell icon at the top right.

</details>

<details>
<summary><b>What can be undone</b></summary>
<br>

Before an assistant changes something through Burrow, Burrow keeps a backup. Open **Agents > Changes** to see every change, grouped by session (one per connection), with the file differences for edited files. Click **Undo** on one change or **Undo session** to roll back everything from that session, newest first. If you edited the same thing again afterwards, Burrow asks before it overwrites your edit.

What can be undone: written, uploaded, moved, copied, packed and deleted files and folders (folders up to 500 MB), permission changes, new folders, unpacked archives, keys added to `authorized_keys`, saved servers, keys, snippets and tunnels, deploys (rolled back to the previous release) and app environment variables. Arbitrary commands and typing into a terminal can't be undone and are marked that way. Backups of server files are kept on that server in `~/.cache/burrow-undo`, file contents Burrow saw are kept encrypted next to your vault, and both are removed after 14 days or when you forget the session.

For other MCP apps, see `mcp/claude_desktop_config.example.json`. The `skill/burrow` folder contains a guide that teaches Claude how to work with Burrow well; copy it to `~/.claude/skills/burrow/`.

</details>

You can also run Claude Code or Codex in a tab inside Burrow: open **Agents > Chat**. A side panel shows every action it takes on your servers.

## The same on all your computers

Turn on sync on two computers with the same sync password. They find each other on your network and keep servers, passwords, keys, snippets, tunnels, apps and settings the same. A computer that only sends is the main one: where a server differs, its version wins on the others.

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/sync-dark.svg"><img src="docs/images/sync-light.svg" alt="Two computers on the same network exchange encrypted changes: a new server, an edit and a removal"></picture>
</p>

Not on the same network? Sync through a folder that Syncthing, OneDrive or Dropbox keeps the same. No second computer at hand? Export everything into one `.burrow` file locked with a password of at least 12 characters.

## On your phone

[Burrow for Android](https://github.com/PanPeryskop/Burrow-Mobile) is a separate app with the same servers, keys and snippets. A server goes down while you are out: the phone tells you, and you restart the service or read its logs from the notification.

<p align="center">
  <img src="docs/images/phone-home.webp" width="30%" alt="The list of servers on a phone, each with its own shape and colour">
  <img src="docs/images/phone-terminal.webp" width="30%" alt="A command typed on a phone shows running services and recent requests, with keys for Ctrl, Esc and arrows above the keyboard">
  <img src="docs/images/phone-watch.webp" width="30%" alt="nginx stopped on web-1. After a tap on Restart all servers are fine again">
</p>

To bring your servers over, turn on **Settings > Sync** here and **Tools > Sync** on the phone, with the same password and in the same Wi-Fi. Away from home, both can sync through a shared folder.

<p align="center">
  <a href="https://github.com/PanPeryskop/Burrow-Mobile"><img src="docs/images/phone-more.svg" height="48" alt="See Burrow for Android"></a>
</p>

## From the console

```
burrow list                    show saved servers
burrow ssh web                 open a terminal in the app
burrow files web /var/www      open files in the app
burrow run web "uptime"        run a command and show what it prints here
```

Tick **Add the burrow command to PATH** when you start Burrow for the first time, or later in **Settings > General**. `burrow` alone opens the app and gives the console back. If Burrow already runs, it brings up its window.

`burrow run` has to be turned on in **Settings > Files and safety** first, and it refuses dangerous commands unless you add `--yes`. The same page turns on `burrow://ssh/web` links, for your notes and wikis.

## Make it yours

Four themes, one of them light, any accent color, and an interface size slider. A fifth one has high contrast, and everything works from the keyboard and with a screen reader.

<p align="center">
  <img src="docs/images/themes.webp" alt="Dark and light themes and several accent colors are switched in Settings">
</p>

## Install

| System | Download |
|---|---|
| Windows (most PCs) | [Burrow for Windows x64](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-windows-x64.exe) |
| Windows on ARM (Surface Pro X, Snapdragon laptops) | [Burrow for Windows ARM64](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-windows-arm64.exe) |
| macOS (Apple Silicon, M1 and newer) | [Burrow for macOS](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-macos-arm64.dmg) |
| Linux x86_64, any distribution | [Burrow AppImage](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-linux-x86_64.AppImage) |
| Debian, Ubuntu x86_64 | [Burrow .deb](https://github.com/PanPeryskop/burrow/releases/latest/download/Burrow-linux-amd64.deb) |
| Android 10 and newer | [Burrow for Android](https://github.com/PanPeryskop/Burrow-Mobile#install) |

Older versions and checksums are on the [Releases](../../releases) page.

- **Windows:** no admin rights needed. The installer adds Burrow to the Start menu and, if you tick the box at the end, to your desktop.
- **macOS:** open the `.dmg` and drag Burrow to Applications.
- **Linux:** make the `.AppImage` executable and run it, or install the `.deb` package.

Burrow checks for new versions when it starts and shows an **Update** button when one is out. On Windows it installs the update and restarts by itself, but only after checking that the installer is signed with the Burrow release key. Updates don't add a desktop shortcut, and after an update Burrow shows what changed (also under Settings > General > What's new). You can turn update checks off in Settings.

## Getting started

1. Take your servers from `~/.ssh/config`, PuTTY, WinSCP, Termius, Ansible or Tailscale, or click **New server**, enter the server address, your username and a password or key, and save. For Tailscale SSH you need neither: your tailnet decides who may log in.
2. Click the server to open a terminal. The folder icon opens its files, and the three dots show everything else.
3. Use the sidebar for apps, monitoring, security, backups, agents and settings. Tunnels, snippets, scenarios and past connections are tabs at the top of **Servers**, keys are under **Security**.

## Your data

Everything you save lives in one encrypted file on your computer. Burrow has no account and no cloud: your data leaves your computer only over your own SSH connections, through sync if you turn it on, or through an AI assistant or the AI helper when you use them.

<details>
<summary><b>How it is encrypted, and everything Burrow connects to</b></summary>
<br>

Everything you save lives in one file on your computer (`%APPDATA%\Burrow\vault.json` on Windows). The commands you ran in terminals are kept next to it in `commands.dat`, encrypted the same way, and backups go to the folder you pick (Documents\Burrow backups by default). The file is encrypted, so it is useless to anyone who copies it:

- **Windows:** with your Windows account (DPAPI).
- **macOS:** with a random key kept in your Keychain. After an update macOS may ask once more whether Burrow can use it.
- **Linux:** with a random key kept in your system's password store (Secret Service, such as GNOME Keyring or KWallet).
- **Master password:** if you set one in Settings > Files and safety, or your system has no password store, Burrow asks for it each time it starts. Nobody can recover it, so write it down. Until you type it, alerts, scheduled backups and AI agents can't use your servers.

Programs that run under your account while Burrow can open the file may read it too, so this does not replace a lock screen and up-to-date software. The key never leaves your computer: to move to another one, use a `.burrow` export or sync, not a copy of the data folder. If you come from Burrow 0.7.3 or older on macOS or Linux, the first start encrypts your data by itself. The old readable copy (`vault.before-encryption.json`) stays next to it until Burrow has opened the encrypted file on a later start, and is then deleted. Backups you made of the old data folder are still readable, so delete them.

Burrow itself sends nothing anywhere except your SSH connections, the update check (which also fetches the release notes after an update) and, if you have domains on the Monitoring page, a TLS connection to each of them twice a day to read its certificate. With alerts on, Burrow also connects to your servers and opens your apps' sites every few minutes, and shows notifications through your system. When a connection to a server fails and the server doesn't answer, Burrow briefly connects to 1.1.1.1 to tell whether your computer is offline. If you turn on sync, Burrow announces itself on your local network and exchanges your data, encrypted with the sync password, only with other Burrows that know that password. When you click **Look again** and it still finds no other Burrow, it sends a few pings that stop at your own routers to learn the networks behind them, and looks for Burrows there. If you connect an AI assistant, whatever it reads through Burrow goes to that assistant's provider. The same goes for the terminal AI helper: when you use it, the text you ask about and the last lines of that terminal go through Claude Code or Codex to their provider. Use **Settings > Sync and export** to export an encrypted `.burrow` file you can carry to another computer or keep as a backup.

</details>

## Building from source

You need [Rust](https://rustup.rs). Run `cargo build --release`; the app ends up in `target/release`.

Fonts: Inter and JetBrains Mono, both under the SIL Open Font License (see `assets/fonts`).

## License

Burrow is released under the [MIT License](LICENSE).
