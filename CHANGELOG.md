# Changelog

## 1.5.1

- Copying works again. Since 1.1.0 Burrow said "Copied", but the text could only be pasted inside Burrow, not in other programs. Pasting from other programs with Ctrl+V works again too.
- Links open in the browser again, also the address of a tunnel and **Open** on an app.

## 1.5.0

- A running tunnel shows its address on the **Tunnels** page. Click it to open it in the browser, or copy it with the button beside it. Tunnels to port 443 or 8443 open with `https`.
- A tunnel open to your whole network shows a second address, the one for your other devices.
- A SOCKS proxy and a remote tunnel are not pages to open on this computer, so their address can only be copied.

## 1.4.1

- Sync takes over changes that a laptop used to skip. A server you no longer mark as production on the main computer is now ordinary on the others too, also when they already said "already up to date".
- When one computer only sends, or yours only receives, the version of the sending computer wins. Passwords and other things only the laptop knows stay there. Burrow says what it replaced.
- Connecting to a server no longer makes a computer count as the one with newer data.
- You choose what agents ask about on production servers: before any change (as until now), before risky actions, or the same as on other servers.
- You can turn off the question about files with passwords, such as `.env`, without showing agents the passwords saved in Burrow. The question can also be answered for 15 minutes.
- Plain looking, such as `uptime`, `df -h` or `docker ps`, no longer asks on production or with "Ask before anything that changes something".
- The question of an agent says why it is asked, also when another entry of the same server is marked as production.
- `crontab -l 2>/dev/null` and reading JSON from `curl` with Python no longer count as dangerous.
- Burrow remembers the size of its window again. Since 1.4.0 it forgot it at every start.

## 1.4.0

- The icon beside the clock shows the Burrow logo. Until now Windows showed an empty default icon.
- macOS and Linux have the icon too: in the menu bar on macOS, beside the clock on Linux desktops that show such icons. Closing the window keeps everything running there as well. On a desktop without such icons, for example GNOME without the AppIndicator extension, Burrow stays in the taskbar while there is something to do, as before.
- Only one Burrow runs at a time. Starting it again, also with `burrow` in a console, a link or a `.burrow` file, brings up the window that is already open, even when it waits for the master password.
- An update waits until the old Burrow has closed instead of stopping with "Error opening file for writing".

## 1.3.0

- Closing the window keeps Burrow running beside the clock, so tunnels, terminals, scheduled backups and alerts keep working. Until now this happened only with alerts on. On macOS and Linux it stays in the taskbar while a tunnel, scheduled backups or alerts are on. You can turn it off in **Settings > General**.
- On Windows the Burrow icon is beside the clock all the time Burrow runs. Click it to bring up the window, right-click it to quit.
- A tunnel can be opened to your whole network with one click, also when you forward a service. Burrow shows the address for your other devices. New tunnels are still only for this computer.
- Starting Burrow again opens the window that waits beside the clock, not a second copy.
- Settings have a **General** tab with starting, closing, updates and data.
- The `burrow` command is offered when you start Burrow for the first time, and is one switch in **Settings > General**. `burrow` alone opens the app in the background and gives the console back at once.
- A service you forward starts also when you close the window right away.

## 1.2.0

### Safer
- New servers are closed to AI agents until you open them. Only you can confirm the identity of a new server, also when an agent connects first.
- Agents get the full text of a snippet approved, not just its name, and can't type a dangerous command in pieces.
- Files with secrets on a server need your approval when agents may not see secrets.
- With a master password, agents and the console go through the Burrow window and never get the key to your data.
- The list of dangerous commands knows many more of them.
- Jump hosts have their identity saved and checked, like every other server.
- When a team changes the address of a server, your saved password is no longer sent there.
- Exports need a password of at least 12 characters and are harder to guess.
- New Python apps listen only on the server itself, unless you choose otherwise. Apps you already have stay as they were.
- Deploys and rollbacks on production ask first.

### Fixes
- Commands typed while a terminal connects are no longer lost.
- Changes made by an agent or a second window are no longer overwritten.
- An update waits for your answer when something is still running.
- Saving a file on a full disk keeps the old version.
- Unpacking an archive never replaces your files.
- Undo stops when someone changed the same thing later, and undoes the server before your saved data.
- Syncing keeps both changes when two computers edit different things about one server.
- Alerts about servers on the internet stay quiet when your own internet is down, and alerts don't repeat for a disk that hovers around the limit.
- The end of a command's output is no longer cut off, and one failed connection no longer ends a tunnel.
- Restoring a PostgreSQL backup either works completely or changes nothing.
- The safety copy made before a restore no longer pushes out the backup you are restoring.
- Going back to an older version of an app never picks a newer one.
- A link to a file on a server opens the file.
- Questions show everything they are about: all the servers a command runs on, all the lines you paste, and what an AI agent wants to write.
- Text found in the file editor is marked.
- The list of databases no longer hides the description under the buttons.
- `burrow run` always says why the window refused a command, also when you pipe a file into it.
- On a computer without a Downloads folder, a download by an AI agent follows the folders you took away from agents.
- In a narrow window, container details are no longer covered by buttons, and the system and kernel of a server are shown in full.
- The mouse wheel scrolls a deploy log anywhere over it, not only over the text.
- A server keeps its place and its results on the Security page while it is checked again.
- A rollback right after a failed deploy no longer leaves the wrong version running.

### Easier
- On Windows, Burrow keeps watching from an icon beside the clock when you close the window.
- Move tabs by dragging, close the others with a right-click, and list all of them when they don't fit.
- The **+** button opens a recent server or makes a new one. The search starts with the servers you used last and puts exact names first.
- The file editor has line numbers and search. Deleting on a server looks different from moving to the trash.
- Downloads from a terminal show their progress.
- Production is marked in every list of servers.
- History is now called Connections, Logs is Live logs, and Scenarios have their own page.
- Services and Server state remember one chosen server, with a menu of everything else you can open on it.
- Hide pages you don't use in Settings > Appearance.
- Server menus, the server editor, terminal settings, agent permissions and the security check are shorter, with rare options tucked away.
- Messages no longer cover the buttons of the server editor, and nothing overlaps in small windows.

### Faster
- Searching a terminal reads only new lines, long lists draw only what you see, and an idle window rests.
- Commands for many servers connect to all of them at once.

## 1.1.1

### Fixes
- Move file pickers, periodic saves, Windows Hello checks and disk reads off the UI thread so the window never freezes.
- Abort stale background tasks and connecting SSH sessions when a tab or tool window closes, and fix sorting when releases share a version.
- Fix macOS Cmd+C/Cmd+X in the terminal, modal shortcut leaks, focus traps and custom shortcut conflicts.
- Fix DPI window sizing, scroll area clipping, narrow window collisions and scrolled editors across all pages.
- Redesign the new-connection `+` button on the tab bar, improve text contrast on bright accents and avatars in every theme, and ask before discarding planned changes, scans or workspaces.

## 1.1.0

Anything that could get in your way is off until you turn it on in Settings.

### Safer
- Choose your own master password, and lock Burrow after a while without use or with Ctrl+Shift+L. On Windows you can unlock it with Windows Hello. You decide whether AI agents may keep working while it is locked.
- Encrypted backups. Your recovery key opens them, also without Burrow, with the free `age` program.
- Log in with an SSH certificate or a hardware key (FIDO2), and share your SSH agent with a server you trust.
- Give an agent full access to one server for 30 minutes, 2 hours or longer, and choose per server when it has to ask.
- **Only let them plan**: agents prepare changes, and nothing happens until you run them on the Changes page.
- Firewall rules and user accounts can be changed on the Security page. Burrow logs in again after a change and puts the old setting back if it can't.

### Terminal
- Open your last tabs again after a start, or save a set of terminals, files and tunnels as a workspace.
- Up to four terminals in one tab, also from different servers.
- Commands you used before show up in gray after the cursor. The right arrow accepts them.
- Mark where each command starts and ends: copy the output with one click, jump between commands, see how long each took and which failed.
- A notification when a long command finishes in a tab you are not looking at.
- Record a terminal and play it again. Passwords and tokens Burrow recognizes are hidden before anything is saved.
- Change the keyboard shortcuts in Settings > Terminal.

### Files
- Open and save files that need root. Burrow asks for your sudo password and never saves it.
- Compare two folders, also on two servers, and copy only the differences.
- See pictures, the end of a log, CSV tables and JSON without downloading them.

### Servers
- **Logs**: many files, services, containers and pm2 apps from many servers in one live list.
- Load, memory and disk over time, and how many days are left before a disk is full.
- Compare the state of two servers.
- Docker: a shell in a container, images, volumes, Compose projects and cleaning up.
- Look into PostgreSQL and MySQL databases: tables, rows, questions in SQL and export to CSV. Burrow only reads there.
- Tunnels the other way round, to show on a server something that runs on your computer.
- **Dates**: when certificates and domains end and which keys are old, with export to your calendar.
- A status page made of the servers and apps you pick, as one HTML file you can deploy.

### Apps
- See which files will change before you deploy.
- Deploy a git branch as a separate preview, and have it removed after a few days.
- Run a command before and after the new version starts, and make a backup first. When one of them fails before the start, the old version stays.

### Automation
- Scenarios: several commands one after another, with a check after each step and a question before the risky ones. Save one as a Markdown guide.
- Run a snippet every few hours and hear about it only when its output changes.
- `burrow list`, `burrow ssh web`, `burrow files web` and `burrow run web "uptime"` in any console, and `burrow://` links that open a server from your notes.

### Moving in and sharing
- Take servers from PuTTY, WinSCP, Termius, Ansible and Tailscale, and let the normal `ssh` command know the servers you keep in Burrow.
- Sync through a folder kept by Syncthing, OneDrive or Dropbox, for computers that are not on the same network.
- Share chosen servers with a team through a git repository or a shared folder. Everyone has their own key, and your passwords stay yours unless you share them.
- The first start shows three steps: take your servers, add one and check its connection, connect an AI assistant.

### For everyone
- Everything works from the keyboard, and the place you are at is clearly marked. Ctrl+F6 takes the keyboard out of a terminal and back.
- Screen readers get the names of buttons, fields and lists, the text of a terminal and messages as they appear.
- A new theme, **High contrast**.

### Fixed
- Programs given with their full name, such as `cmd.exe`, are found.
- A copy installed with Scoop no longer tries to update itself around Scoop.

## 1.0.0

### Your data is encrypted on every system
- On macOS the key is kept in your Keychain, on Linux in your system's password store (GNOME Keyring, KWallet). Without one, Burrow asks you to choose a master password.
- Your existing data is encrypted by itself at the first start. A readable copy is kept until Burrow has opened the encrypted file once more on a later start, and is then deleted.
- If the key is missing, Burrow says why and changes nothing.
- **Close AI agents that still use the old Burrow before you update on macOS or Linux.** An old Burrow can't open the encrypted data, but it doesn't damage it.

### New look, made for laptops
- The sidebar has 7 places instead of 16, and related pages are tabs at the top: tunnels, snippets and history are under **Servers**, services and server state under **Monitoring**, keys and known servers under **Security**, and chat, access and changes under **Agents**. On small screens the sidebar shrinks to icons with names.
- Everything fits on a 14-inch laptop: lower headers and rows, more servers and files on screen, dialogs that scroll. Burrow remembers its window size and never opens larger than your screen.
- Server cards show the address and have their own buttons for files and for all other actions. Enter in the search connects to the highlighted server.
- Tabs shrink and scroll, and the **+** button, the search and the bell are always visible.
- Settings are split into six sections.
- Errors stay on screen longer, are always red and can be read again under the bell.

### Asks before it is too late
- Deleting a server, key, tunnel or snippet, clearing a log, closing a connected terminal or a tab with unfinished work, and quitting while something is running now ask first and say what is affected.
- Running a snippet on many servers shows the list of servers, with production ones marked.
- Typing into all terminals shows where the text goes, with a banner and a Stop button. The warning about risky commands now works there and inside tmux too, and recognizes many more commands.
- A new server's identity is shown for you to confirm before any password is sent. When a known identity changes, Burrow explains what it means before you can accept it.

### Files
- Deleting on your computer moves files to the Recycle Bin or Trash.
- New file, rename, move and compress never overwrite something that is already there, and copying asks before it replaces files.
- The editor and Open in VS Code notice when the file changed on the server in the meantime. Unsaved text is not lost when saving fails. Files you edit in another program are uploaded also when the tab is in the background.
- Uploads keep the owner, permissions and links of the file they replace. A download that could not read some files says so instead of looking complete.
- Arrow keys, Enter, Backspace, Page Up and Page Down work in the lists. Hidden files are off by default, with a link to show them.
- Working with big local folders no longer freezes the window.

### Terminal
- The mouse works in htop, tmux, vim and similar programs. Bold and italic text, Shift+Page Up and Shift+Page Down.
- A selection stays on its text when new lines arrive.
- Making the window smaller while a full screen program runs no longer closes Burrow.
- Large output is displayed many times faster.
- Pasted text can't secretly run commands.
- Ctrl+K now goes to the shell. The search opens with Ctrl+Shift+K there, and you can switch it back under Settings > Terminal.

### Connections
- Servers that ask for a code or a push confirmation (two-step login) work.
- A tunnel notices when its connection drops and connects again. Stopping it also closes the connections that go through it, and editing a running tunnel restarts it. Burrow warns you about tunnels open to your whole network.

### Agents
- Agents ask before risky actions on new installs. If you use the old default, **Never ask**, Burrow shows a question once after the update and you choose how it should work.
- Agents can read and write files on your computer only in folders you allow, your downloads, temporary files and the folders of your apps. For other places Burrow asks, and folders with keys, passwords or startup programs are always off limits.
- A server you blocked for agents stays blocked, also when an agent adds it again under another name.
- The approval window shows the whole command and marks production servers.
- Many more kinds of passwords and tokens are hidden from logs and from the AI helper.
- Undoing a change checks the backup first and doesn't remove files that appeared later.

### Apps
- Files that look like secrets (`.env.production`, private keys, `.npmrc` with a token) are not uploaded. Add a line like `!.env.production` to `.burrowignore` if your app needs one.
- Static sites no longer serve files whose name starts with a dot. **Deploy your static sites once more** to apply this to the ones you already have.
- Stop a running deploy before the new version goes live.
- Sync with delete leaves ignored files on the server alone, and keeps what it removed for 14 days.
- **Prepare server** says what it will install as root before it starts.

### Backups, security and alerts
- Every backup is checked after it is made, and a safety copy is taken before a restore. A failed scheduled backup is tried again after an hour. Backups can be stopped.
- The scheduled tasks editor doesn't overwrite changes someone else made on the server, and no longer mixes up your tasks with root's.
- **Update all servers** stops at the first server where something goes wrong. Turning on the firewall no longer opens database ports.
- Replacing a key is saved step by step, also when you leave the page.

### Sync and moving
- Syncing two computers no longer deletes or mixes up servers, keys and snippets that differ between them, and never changes what agents may do.
- Sync has a new, safer login. **Update Burrow on all your computers**: older versions can't sync with this one.
- **Leave out all secrets** in an export now also leaves out private keys and app secrets. Backup plans are included in exports and sync.

### Other
- Updates download on slow connections too.
- Newer SSH library with fixes for many known security problems.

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
