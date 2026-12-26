# Local session storage

To use SQLite for new local sessions, set `backend` in the existing `[session]`
table in `$JCODE_HOME/config.toml` (default `~/.jcode/config.toml`).

```toml
[session]
backend = "sqlite"
```

`JCODE_SESSION_BACKEND` overrides this setting. Set it in the environment of
the daemon as well as its clients. Restart an older daemon before using this
feature. All processes sharing a home must understand the SQLite format.

The default `file` backend stores a JSON snapshot and an optional JSONL journal.
Both settings keep existing sessions in their original format. Returning to
`file` affects new sessions only. Older Jcode releases cannot open SQLite
sessions. This setting does not change hosted storage or the wire protocol.

## Migrate existing sessions

Close all Jcode sessions and stop writers sharing this home. Keep them stopped
until migration finishes. Run `jcode session migrate-to-sqlite` or add `--json`
for a machine-readable report. The command leaves the configuration unchanged.

For each session the command reads the snapshot and replays its journal, writes
a temporary database, compares the decoded transcript, and checks for source
changes. It publishes the verified database before removing the original JSON
and JSONL files. Each session is independent. If a later session fails, earlier
conversions remain in place. The command reports failures and exits nonzero.
Run it again after addressing failures. Existing databases are skipped. If both
formats exist for the same ID, normal reads prefer SQLite. Inspect both versions
before resolving a conflict. The migration never overwrites a database.

## Storage layout

Each `sessions/<id>.sqlite3` database holds one metadata row and ordered entries
for messages, environment snapshots, memory injections and replay events. A save
commits metadata and entries together. SQLite's rollback journal keeps change
detection based on the main file's modification time working. There is no JSON
or JSONL transcript mirror. The recent-session index, telemetry, and separate
tool state have their own lifecycles. Explicit uploads to a helper that requires
JSON use a temporary export removed when the command returns.
