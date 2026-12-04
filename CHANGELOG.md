# Changelog

## 0.7.3

### Connecting
- Burrow logs in to servers that need no password or key, such as Tailscale SSH, where your tailnet decides who may log in. Leave the password and key empty and connect.
- When Tailscale asks you to approve a login in the browser, Burrow opens the approval page for you and waits up to 2 minutes. If you don't approve in time, the error shows the link.
- Burrow opens the approval page only for servers in your tailnet and only when you connect yourself. Alerts, scheduled backups and agents never open the browser: they show the link in the error instead.

## 0.7.2

### Fixes
- If Burrow cannot start or stops because of an error, it now shows a window saying why and saves the details to `crash.log` in its data folder.

## 0.7.1

### Fixes
- The Windows installer works on computers without the Microsoft Visual C++ runtime. Burrow no longer needs it.

## 0.7.0

### Security check
- New **Security** page: Burrow checks how each server is protected: password logins, root logins, firewall, fail2ban, automatic security updates, waiting updates and whether a restart is needed.
- Fix each one with a click. Before turning off passwords Burrow makes sure you log in with a key, and after every SSH or firewall change it logs in again; if it can't, it puts the old setting back.
- **Who can log in**: see every key that can log in to a server, which ones are in your Keychain and which are unknown, and remove the ones you don't recognize. A copy of the old list stays on the server.
- **Replace a key everywhere**: Burrow makes a new key, puts it on every server that uses the old one, checks it works and only then removes the old one.
- **Update all servers**: installs waiting updates one server at a time, production servers last, and tells you which ones need a restart.

### Backups to your computer
- New **Backups** page: back up PostgreSQL and MySQL databases (also ones running in Docker) and folders to your computer. Burrow finds the databases on a server for you.
- Run them by hand or every few hours while Burrow is open, keep the newest copies and delete older ones by themselves.
- Restore a backup to the server with one click.

### Alerts
- Burrow can watch your servers in the background and send a system notification when one stops answering, a disk fills up, a service fails, a container keeps restarting, a site returns errors or a certificate is about to expire. It tells you again when a server is back.
- Closing the window keeps Burrow running in the taskbar while alerts are on. Turn alerts on and pick what to watch on the Monitor page.
- Ignore a problem you already know about, such as a service that always fails inside a container, and Burrow stops warning about it.

### Terminal
- Search the terminal and its scrollback with Ctrl+Shift+F.
- Links are clickable with Ctrl+click. A `localhost` link from a server opens on your computer through SSH.
- When a program on the server starts listening on a port, Burrow offers to open it on your computer.
- Burrow knows which folder the terminal is in: right-click > Open files here, drop files on the terminal to upload them there, or select a file name and download it.
- **History**: commands you ran on each server are kept on your computer, encrypted. Search them in the new History tab or with Ctrl+K, run them again or save them as snippets. Passwords typed at prompts are never kept.
- **Notes** in the Session tab: write down how a server works. Commands in `backticks` or code blocks run with a click.

### Snippets
- Snippets can ask for values: write `{{name}}` or `{{name:default}}` and Burrow asks before running. Agents pass them with `params`.
- Turn on **Stop at the first error** to run a snippet as a runbook.

### More tools for each server
- **Disk usage**: see what fills a disk, folder by folder, and clean up logs, package caches and old Docker images with one click.
- **Scheduled tasks**: cron jobs in plain words, with when each runs next. Add, edit, pause, delete or run one now.
- **Open database**: open psql or mysql in a terminal, or make a tunnel and copy the address for DBeaver, TablePlus or pgAdmin.
- **Wake up**: add a MAC address (Burrow can find it) and wake a computer on your network with Wake-on-LAN.
- When a connection fails, Burrow checks the address, the port and SSH and tells you what is likely wrong, with a fix where it can: another SSH port, a wake-up, a key to pick or an old server identity to forget.

### Also
- Ctrl+K now also finds disk usage, scheduled tasks and databases for a server, starts and stops tunnels, and deploys apps.
- Export only some servers to a `.burrow` file, with their keys, tunnels and apps, and leave out passwords if you like.

## 0.6.3

### Sync between your computers
- Turn on sync in Settings on two or more computers with the same sync password, and they find each other on your network by themselves.
- Hosts and their passwords, keys, snippets, tunnels, apps, known servers and settings stay the same everywhere. Edits and deletions travel too; if both computers changed the same thing, the one saved later wins. Things you added on both computers (the same server or snippet) are not doubled.
- Pick what each computer does: sync both ways, only receive newer data, or only send its data.
- Sync when you click **Sync now**, or automatically when Burrow starts.
- Everything goes straight between your computers, encrypted with the sync password, never through the internet. A computer with a different password sees nothing.
- A computer behind a second router can still sync: add the address of a computer, or a whole network like 192.168.1.0/24, and Burrow looks there too.
- Agent permissions, agent chat, the editor and the sync settings themselves stay on each computer, so one computer can never give agents more power on another.

### Open a server app on your computer
- Click **Forward** next to a pm2 app or a Docker container on the Services page or in the Running tab. Burrow finds the port it listens on, picks a free port on your computer and opens it in your browser at `localhost`.
- Keep it forwarded every time Burrow starts, or stop it with one click. The rule also shows up under Port Forwarding.
- The ports each app listens on are shown next to its name.


### Services: pm2, Docker and systemd
- New **Services** page: what pm2, Docker and systemd run on a server, with status, CPU, memory, restarts and uptime. Failed ones come first, and processes that restart a lot are highlighted.
- Restart, stop or start them with one click. On production servers Burrow asks before stopping or restarting.
- Read their logs in a panel at the bottom that you can drag to any height; it follows new lines.
- The **Running** tab next to a terminal shows pm2 processes, containers and failed services for that server, with a log preview.
- Agents get `list_services` and `service_logs`.

### Persistent terminals
- Open a terminal that keeps running on the server in tmux: dropped connections, sleep and closing Burrow no longer stop what runs in it.
- Reattach from the host menu > Persistent terminals, end old ones there, or make every terminal persistent in Settings.
- The mouse wheel now scrolls programs that use the mouse, such as tmux and htop.

### Server state
- New **Server state** page: one click reads a server's services, open ports, scheduled tasks, users, packages, certificates and disks.
- Scan again later and see exactly what changed: a new port, a removed cron job, an upgraded package, a disk filling up.
- Agents get `server_state`, so they learn a server in one call.

### Open in VS Code
- Right-click a server file > Open in VS Code, or use the new button in the built-in editor. Every save goes straight back to the server, unless the file changed on the server since you opened it. The local copy is deleted when you stop editing.
- Pick your editor in Settings > Files: Burrow lists the ones you have installed (VS Code, Cursor, Windsurf, Zed, Sublime Text and more).

### Certificates
- Monitor now checks the HTTPS certificates of your apps' domains and any domain you add, twice a day. It warns you 14 days before one expires, and right away if one is not trusted or was issued for another name.

### Move to another computer
- Export everything Burrow knows into one `.burrow` file: hosts and passwords, keys, snippets, tunnels, apps, settings, connection history, server scans, agent changes and the agent log. Pick what goes in.
- The file is compressed and locked with a password. Double-click it on the other computer (or use Import) to see what's inside, then add it to what's there or replace it.
- Backups made by older versions still import. If a file's settings would give agents more power or change the editor Burrow starts, the preview warns you first.

### Also
- Snippets run on many servers group identical output and show how the odd ones differ. Agents get the same grouping from `run_command_on_many`.
- Burrow is now released under the MIT License.

### Fixes
- Safety fixes for app server folders, AI model names, very long command output, scripts opened from a server, update checks and adding Burrow to Claude Code.
- Sync keeps which servers agents may use on each computer, and ignores look-alike sync messages from outside your network.
- When sync finds no computer nearby, it looks behind your other routers by itself, so a computer behind a second router no longer needs an address typed in.
- Importing a `.burrow` file warns you first if it would turn on sync or change the agent chat command.

## 0.4.2

### Fixes
- Risky command warnings now also catch commands typed or pasted quickly on a slow connection, before the server echoes them back. Enter on production servers waits a moment for the echo.
- While a warning or paste confirmation is open, the terminal ignores keys, so "Run anyway" always runs the command you saw.
- Burrow no longer touches servers that agents are blocked from, or may only read, when it prepares an undo.
- Undoing an agent change only puts back what that change did. Your own edits made while the agent was working stay, and app status changes no longer count as conflicts.
- The terminal AI helper now switches off every MCP server in Codex, so it really can only answer.
- What's new is only fetched when update checks are on.

### Undo what AI agents changed
- New **Agent changes** page: every change an assistant makes through Burrow is listed by session, with a backup taken first.
- Undo a single change or a whole session, newest first. Edited files show a line-by-line diff.
- Covers files and folders (write, upload, move, copy, delete, pack, unpack), permissions, new folders, keys added to `authorized_keys`, saved hosts, keys, snippets and tunnels, deploys and app environment variables.
- If something was edited again after the agent, Burrow asks before overwriting it. Backups are cleaned up after 14 days.

### Safer terminals
- Mark a server as **Production**: its tabs get a red marker and Burrow holds Enter on risky commands such as `rm -rf`, `DROP TABLE`, `shutdown`, `chmod -R 777` or `curl ... | sh`, explains the risk and waits for you.
- Works for typed commands, multi-line pastes, snippets and typing into all terminals at once. Choose production servers only, every server, or off.
- Agents get the same check: with "Ask before risky actions" on, dangerous commands always need your approval and the dialog says why.

### AI helper in the terminal
- Right-click > **Explain with AI** explains an error or any selected text in plain words and suggests a fix.
- **Ctrl+Shift+Space**: describe what you want and get a command to insert with one click.
- Uses Claude Code or Codex installed on your computer, with no tools, so it only answers. Passwords, tokens and private keys are hidden before anything is sent.

### Look and feel
- Four app themes (Midnight, Graphite, Fjord and the light Daylight), any accent color and an interface size slider.
- Four new terminal themes, cursor style (block, bar, underline), cursor blink and line spacing.
- Clearer settings page, larger buttons and inputs, visible sliders and a tidier Keychain page.

### Updates
- Updating no longer adds a desktop shortcut.
- After an update Burrow shows what's new, also available under Settings > Updates.
