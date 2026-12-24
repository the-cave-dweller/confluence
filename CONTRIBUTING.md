# Contributing

## Language

| What | Language |
|---|---|
| Identifiers, comments, log messages, commit messages | English |
| Interface texts | English source string with its Spanish translation |
| `README.md` | Spanish |
| The rest of the docs | English |

A new interface text goes at the end of the table in `crates/confluence-app/src/i18n.rs`. The Qt interface reads that
table when it is built; a text that only the Qt interface shows goes in `qt/texts.json`.

## Two interfaces, one service

The background service (`confluenced`) does the work. The GTK interface (`crates/confluence-app`) and the Qt
interface (`qt/`) are clients of it and offer the same things: a change that the user can see goes into both.

## Tests

```bash
cargo test --workspace
python3 tests/daemon_smoke.py
```

`tests/ui_shots.py` and `tests/qt_shots.py` take screenshots of each interface on a virtual display. The tests use
the demo account (`CONFLUENCE_DEMO=1`) in a temporary home folder. Never point a test at a real Matrix, WhatsApp or
Telegram account.

`telegram-api.env` holds the builder's own Telegram credentials and is never committed.

## License and commits

Confluence is covered by the [Reserved Commerce Covenant 1.0](LICENSE). Its section 3 welcomes contributions. The libraries it
uses keep their own licenses.

The people who publish a change sign it. The author and committer of each commit, and any `Signed-off-by` or
`Co-authored-by` trailer, name the people who publish that change and answer for it. Before you push, check the
author, committer, trailers, source headers, pull request text and release files, and turn off credits that a tool
adds by itself. Preserve existing credits, mandatory disclosures and third-party notices.

Describe how you tested the change and identify the permissions you can grant. You retain your copyright. The
maintainer must obtain permission for the intended uses before including a submission. Keep all applicable notices
and licenses intact.
