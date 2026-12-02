# Changelog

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
