# Changelog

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
