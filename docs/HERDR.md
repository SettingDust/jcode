# Using Jcode in Herdr

[中文使用指南与可选侧栏配置](herdr-integration-plan.zh-CN.md)

## Herdr App and herdr-core (`hc`)

Launch `jcode` in an App terminal. Jcode reports status through OSC 7501 so the Agents list can show it and unnamed tabs can follow the terminal title. Manually named tabs keep their names. Check `hc ls` for the agent and status and `hc get <address>` for the title. Set `JCODE_HERDR_TITLE=0` to omit the title. The sidebar TOML below applies only to Herdr TUI.

In Herdr App, the first visible worker opens a background `Workers · <session name> · <ID suffix>` tab in the parent session’s space. Herdr places additional workers side by side in that tab. Other sessions get separate tabs, even in the same project. Keep the generated tab name so Jcode can find it. Explicit headless mode opens no tab.

Jcode starts visible workers as native `hc` children. Herdr still shows their status, including when they need input, but skips their sounds and popups. The main session keeps its normal alerts. Run `python scripts/herdr-app/install.py --update-agents` to keep compact worker rows on an existing Jcode layout.

When a spawned worker finishes, fails, crashes, or is stopped, Jcode closes its pane and its terminal viewers even when focused. Herdr removes the tab when the last pane closes. Waiting for input keeps the worker open. Results still go to the coordinator. On Windows, idle worker shells exit immediately. Running PTY commands keep their hosts until Jcode saves the output and exit status.

From the repository root, run `python scripts/herdr-app/install.py` to copy the `main` layout to `jcode`. Select `jcode` to use the panels. Switch back to `main` to restore the original layout.

- Toggle the floating cards with the top-right button. Use `/workers on` to open the subagent list and `/workers off` to collapse it. Click Changes or the context card to open the matching tab. The chevrons collapse individual lists. Hover over a card header to reveal its drag handle and pin. Drag the handle to move the frameless group. Pin a card to move it independently, then unpin it to return it to the group. Herdr remembers each list’s collapsed state and the positions of the group and pinned cards. The context card stays expanded and shows the session cache hit rate beside the database icon. It divides total cache reads by total prompt tokens across requests with cache data.
- Run `python scripts/herdr-app/install.py --update-float` to refresh the cards and icons in an existing layout.
- The `Timeline` and `Context` tabs sit alongside `Files` and `Changes`. `Alt+X` toggles Timeline and `Alt+M` toggles the right panel by default. The + menu starts Jcode. Tabs and Agents show the animal icon and task title.

For an existing layout, run `python scripts/herdr-app/install.py --update-tree` and use a Jcode client with live tree support. Press Esc twice with an empty prompt or enter `/tree`. During a reply the read-only preview updates about once a second with up to 128 recent events from the current turn, using the first 180 characters per event. Rewind, branch switching and deletion become available when the saved tree returns. Scrolling up, selecting an older event or searching pauses following. Close search and choose **定位当前** to resume. Hiding or switching away from the tree stops renewals and preview generation stops within seven seconds. Excerpts and snapshot parts stay under `~/.jcode/herdr-panels/` on this machine.

For an existing `jcode` layout, run `python scripts/herdr-app/install.py --update-documents` and use a Jcode client with document support. The Documents (文档) tab displays Markdown from `panel` and `side_panel`. Select a page by title. `Alt+M` toggles the tab when a document has focus. A normal content update preserves your selection and leaves a dismissed panel closed.

Jcode writes document titles and text to a separate local `~/.jcode/herdr-panels/<terminal>.documents.json` while the client is active. Remove `~/.jcode/herdr-panels/documents` to restore the terminal viewer. PDFs, interactive terminal pages, SSH sessions and document snapshots over Herdr’s 1 MiB file limit keep the terminal viewer.

Update an existing panel with `python scripts/herdr-app/install.py --update-panel`. In Context, pick a source in the color strip or list. Click a tool block to read its command or arguments and output. Chat blocks show visible messages by role. Navigate older or newer records and page through long text. The panel reads saved active messages on demand and clears the text on session changes. Sources with counts alone have no text preview. Summary ranges use message numbers. Open the original to read visible dialogue on demand. Local snapshots include up to 24 redacted summary previews of up to 4096 bytes each. Source shares estimate saved content and refresh at most once per 30 seconds within a session. The Context tab shows the cache hit rate for the last reported prompt.

The panels support only the default local `JCODE_HOME`. Client snapshots contain task names, models, context, and member activity and stay on this machine. Delete `~/.jcode/herdr-panels/enabled` to disable client snapshots.

## Herdr TUI (`herdr`)

Run `jcode` inside Herdr and check the Agents sidebar. No custom layout is required. Typing keeps the current transcript position by default. Press `Alt+S` in Jcode to toggle this behavior. Jcode reports `idle`, `working`, or `blocked` and uses `title` and `display_agent` to show the session title without renaming the tab.

The built-in Herdr launcher opens visible workers in new tabs in the current workspace. A configured `[terminal].spawn_hook` takes precedence.

- Set `JCODE_HERDR_TITLE=0` before launch to omit the session title.
- Set `JCODE_HERDR_NOTIFICATIONS=both` to keep Jcode's configured turn-completion notifications alongside Herdr's.

Herdr 0.9.5 rejects `rows_by_agent.jcode` with `unknown canonical agent id`. The optional `rows` example in the Chinese guide affects all agents. On versions before 0.9.2, Jcode retries without the resume command if Herdr rejects its syntax.
