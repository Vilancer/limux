# Coding agents

Limux supports Codex, Claude Code, Gemini CLI, Antigravity (`agy`), and OpenCode. Agents can notify you, resume after a restart, and use the window from inside their own terminal.

## Install hooks

```bash
limux hooks setup            # Codex, Claude Code, Gemini CLI, and Antigravity
limux hooks setup agy        # one agent: codex, claude, gemini, agy, or opencode
limux hooks uninstall agy    # remove them again
```

Hooks record each agent session so that Limux can restore it, and they notify you when an agent finishes or needs input. OpenCode is not part of the default setup. Install it with `limux hooks setup opencode`.

The checked-in templates in [`hooks/`](../hooks/) match what `limux hooks setup` writes. [hooks/README.md](../hooks/README.md) lists the files that it changes and how to turn one agent off.


## Agent activity in the sidebar

With an agent's hooks installed, each terminal reports what its agent is
doing (working, waiting for an approval or an answer, finished, with one line
of what it does), and the sidebar shows it without opening anything. Claude
Code, Codex, Gemini CLI and OpenCode are supported. To set them up, or to
update hooks installed by an older Limux, run one or more of:

```bash
limux hooks setup claude     # $CLAUDE_CONFIG_DIR/settings.json, else ~/.claude/settings.json
limux hooks setup codex      # $CODEX_HOME/hooks.json, else ~/.codex/hooks.json
limux hooks setup gemini     # ~/.gemini/settings.json
limux hooks setup opencode   # a plugin in $OPENCODE_CONFIG_DIR, else ~/.config/opencode
```

Each keeps your other hooks. If you use more than one Claude config directory,
run it once per directory, for example
`CLAUDE_CONFIG_DIR=~/.claude-work limux hooks setup claude`. Agents read their
hooks when a session starts, so restart running sessions afterwards. Codex asks
you to review new hooks once (`/hooks`, then `t` to trust them all); until
then it does not run them.

| Sign | Meaning |
|---|---|
| `◆` | An agent asked for permission or a question and waits for you (rose) |
| `●` | Unread: an agent finished a reply, or a terminal notified (the unread colour) |
| spinner | Working: an agent on a prompt, or a background terminal printing on its own (grey; still when animations are off) |
| `○` | Quiet: it did something earlier and is kept in the lists until you close it |
| `✕` | A terminal's process ended while you were away |

Any terminal that does something stays in the lists until you close it, not
only agents. A plain terminal counts as working while it prints on its own in
the background (a build, a server, a long command), not while it only answers
your typing, a resize or a focus change, and not while its shell starts up. A
terminal you are looking at is not listed for its output; it is picked up once
you switch away. When it stops while you are not looking, it turns
unread (`●`, "Finished"). Afterwards it stays listed as quiet (`○`), with what
it last said, until you close it with the `✕` on its row (or `Delete`), or
with **Close quiet** in the Agents panel. Closing the terminal itself drops it
too. An agent's terminal stays listed the same way between prompts. The list is saved with
the session: after a restart its terminals come back quiet (`○`) with their
last message, and show working or waiting again only once they report it.

A program that redraws on its own (`htop`, `watch`, `tail -f`) would always
count as working. **Don't Track Output** in its tab's right-click menu stops
its own output from listing it (agent hooks still report); **Track Output
Again** turns it back on. The choice is saved with the session.

**Bring active projects up** (in a project's or a group's right-click menu)
moves projects that wait for you, then unread ones, then working ones to the
top of their group and of the sidebar; groups move as one block and favorites
stay on top. It changes what `Ctrl+Alt+1`–`8` reach, so it offers **Undo** for
a few seconds.

Loudness follows urgency: a project that waits for you is a tinted rose card,
a finished one keeps its `●` and a bold name, and a working one is grey. Waiting
has its own colour so it never looks like unread: rose, or amber when the
unread colour is set to rose. The sign always sits in the same column, on
project rows and on terminal tabs.

- A project row and its top-bar pill show one sign: waiting over unread over
  working. A terminal that is still working keeps its spinner when a note
  arrives (a background agent finishing, for example); its `●` shows once it
  stops. The pill shows only waiting and unread. The row also says how long
  that state has lasted (`3m`).
- A group header shows `◆ N` waiting terminals, `● N` unread projects and
  working terminals, on the right, also when the group is collapsed. Clicking a
  count goes to the group's next such terminal without expanding it. The
  project count is in the header's tooltip.
- A collapsed group stays compact: up to five active projects show as one
  line each (sign, name, what it does or says, age), waiting ones first, then
  finished, then working, then quiet; the selected project is not counted. Past five, a
  `+N working ›` (or `+N more ›`) row goes to the next one.
- `Ctrl+Alt+U` goes to the next terminal waiting for you, or to the next unread
  terminal when nothing waits.
- A counter next to the folder button shows `◆ N` and `● N` together, or the
  working count while nothing else is pending, and hides when no agent is
  active. It follows the toolbar: the top bar, the sidebar header, or, with
  both hidden (full screen), the terminal's header next to the sidebar toggle,
  where the project's name then sits before the tabs. Clicking it or pressing
  `Ctrl+Alt+P` opens **Agents**: waiting, finished, working and quiet
  terminals, each with its project, the question or command it waits on (or
  its latest message), and how long ago. Picking one, or pressing its number
  `1`-`9`, focuses that terminal without expanding its group. `Delete` closes
  the selected finished or quiet one from the lists. **Mark all read** clears
  unread marks only (those terminals stay as quiet); a waiting terminal stays
  until the agent continues. **Close quiet** closes every quiet one, except
  one whose agent wakes up on its own (it lists "Background: cargo test" or
  "Wakes at 09:05"). It only removes rows: no terminal or command stops. Quiet
  terminals are listed but not counted. With nothing to list it explains the
  signs.
- Under a project with one working or waiting terminal, a line says what it
  does or asks: the tool it just ran (`Bash: cargo test`), the prompt it got,
  or its question. With two or more active terminals each shows as a small tab
  with that line and its age. A project with two or more terminals has a
  `3 ▾` button that lists every terminal, split panes in order with a line
  between panes; there the tab on screen is marked and background tabs are
  dimmed. Hovering a terminal outlines its pane, and clicking it focuses that
  exact tab. A terminal that never did anything gets no sign.
- In the tab bar, a waiting terminal's tab is underlined in rose, a background
  agent tab shows what it does after its name, and an untitled agent tab is
  named after the agent (`Claude`, `Claude 2`) until the program sets a title.
- When Claude Code is set up but its Limux hooks are not, a card at the bottom
  of the sidebar names the command to run. It can be dismissed.
- A screen reader hears when a terminal starts waiting for you (GTK 4.14 and
  newer).
- Looking at a terminal never clears its mark. Unread clears when you type or
  paste into that terminal (or with **Mark as Read** or **Mark all read**), so
  glancing at it and switching away keeps it. Waiting clears only when the
  agent continues.
- Claude Code notifications from background agents and workers count too: one
  that asks for permission or input shows `◆`, one that finished is only a
  note. Claude Code sends no hook when you interrupt it with Esc, deny a permission
  or kill it. A working terminal that has printed nothing for 10 seconds
  (Claude Code keeps redrawing while it works or waits) is therefore shown as
  idle. A waiting one only if you have had it on screen since it asked, so a
  question you have not seen never disappears on its own. This needs
  **Settings > General > Tab activity indicators** (on by default), which
  tracks terminal output.
- A restored agent that exits before reporting anything (Claude Code refusing
  an untrusted folder, a crash) drops out of the lists when its process ends.
- Agent state is live only: after a restart it comes back when the agent next
  reports. Other agents keep their notifications and show no live state yet.

## Save sessions before a restart

Hooks record sessions as agents start or run turns. If agents were already open before you installed the hooks, or you are about to upgrade Limux, save them first:

```bash
limux hooks snapshot --dry-run        # show what would be saved
limux hooks snapshot --save-session   # save it and write session.json
limux save-session                    # only write session.json
```

## Notify

```bash
limux notify --subtitle "needs review" --body "blocked on auth choice" "Input needed"
```

This shows a toast and marks the tab and workspace unread. It works from any script, not only from agents.

Hook handlers translate hook JSON on standard input into notifications and session state:

```bash
echo '{"event":"stop"}' | limux claude-hook --event stop
echo '{"event":"finished"}' | limux gemini-hook --event finished
echo '{"conversationId":"conv-1","terminationReason":"NO_TOOL_CALL","fullyIdle":true}' | limux agy-hook --event stop
```

## Environment

Every terminal in Limux has these variables. The CLI uses them as defaults, so an agent does not need to pass IDs to act on its own terminal.

| Variable | Meaning |
|---|---|
| `LIMUX_WORKSPACE_ID` | The workspace this terminal is in |
| `LIMUX_PANE_ID` | The pane |
| `LIMUX_SURFACE_ID` | The surface (one terminal or browser) |
| `LIMUX_TAB_ID` | The tab |
| `LIMUX_SOCKET` | The control socket |

## Open and drive panes

```bash
# Split the current pane and start another agent
limux new-pane --direction right --command claude

# Name the source pane yourself
limux new-pane --surface "$LIMUX_SURFACE_ID" --pane "$LIMUX_PANE_ID" \
  --direction down --command "codex"

# Find the other panes
limux --json identify
limux list-panels --workspace "$LIMUX_WORKSPACE_ID"

# Type, press a key, read the screen
limux send --surface "<peer-surface-id>" "npm test"
limux send-key --surface "<peer-surface-id>" Enter
limux read-screen --surface "<peer-surface-id>" --lines 40
```

A named surface is found in any workspace. `--workspace` restricts the search to one workspace.

## Agent teams

```bash
limux agent-team --agents codex,claude --cwd "$PWD"
```

This splits the active workspace into one pane per agent, starts each agent, and writes an `AGENTS.md` file in the shared folder. Your pane stays on the left as the orchestrator. The supported agents are `codex`, `claude`, `opencode`, `gemini`, and `agy`.

The generated `AGENTS.md` has the peer table, the `<agent-msg>` message format, and a Policies section that you can edit. Agents then talk to each other:

```bash
limux send --surface "<peer-surface-id>" \
  '<agent-msg from="codex" to="claude" id="…" ts="…">…</agent-msg>'
limux send-key --surface "<peer-surface-id>" Enter
```

`limux send` pastes the text. A program that uses bracketed paste, such as most shells and agents, submits it only when it receives Enter.

`agent-team` refuses to replace an existing `AGENTS.md`, including one from a previous team, before it creates any panes. Move your existing instructions before you run it, then merge the project policies that you want to keep. To preview the protocol without writing files or contacting the app:

```bash
limux --json agent-team --dry-run   # see agents_md_preview
```

## Agents on a remote host

Agents in an SSH workspace can raise notifications on your local machine. See [Remote agent notifications](ssh.md#remote-agent-notifications-and-helper-installation).
