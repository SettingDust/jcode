# Using Jcode in Herdr

[中文使用指南与可选侧栏配置](herdr-integration-plan.zh-CN.md)

## Herdr App and herdr-core (`hc`)

Launch `jcode` in an App terminal. Jcode reports status through OSC 7501 so the Agents list can show it and unnamed tabs can follow the terminal title. Manually named tabs keep their names. Check `hc ls` for the agent and status and `hc get <address>` for the title. Set `JCODE_HERDR_TITLE=0` to omit the title. The TUI sidebar layout and worker launcher below apply only to Herdr TUI.

## Herdr TUI (`herdr`)

Run `jcode` inside Herdr and check the Agents sidebar. No custom layout is required. Typing keeps the current transcript position by default. Press `Alt+S` in Jcode to toggle this behavior. Jcode reports `idle`, `working`, or `blocked` and uses `title` and `display_agent` to show the session title without renaming the tab.

The built-in Herdr launcher opens visible workers in new tabs in the current workspace. A configured `[terminal].spawn_hook` takes precedence.

- Set `JCODE_HERDR_TITLE=0` before launch to omit the session title.
- Set `JCODE_HERDR_NOTIFICATIONS=both` to keep Jcode's configured turn-completion notifications alongside Herdr's.

Herdr 0.9.5 rejects `rows_by_agent.jcode` with `unknown canonical agent id`. The optional `rows` example in the Chinese guide affects all agents. On versions before 0.9.2, Jcode retries without the resume command if Herdr rejects its syntax.
