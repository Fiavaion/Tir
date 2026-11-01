---
name: rassel-repo-is-gospel
description: "When ~/.claude (Rassel) local edits conflict with the remote, the remote repo wins"
metadata:
  node_type: memory
  type: feedback
  originSessionId: 6c3099e8-bafa-4c09-8bbf-38f14a8920d8
  modified: 2026-11-01T22:09:08.859Z
---

When local `~/.claude` (Rassel) changes conflict with the pushed remote, the remote repo is authoritative ("the repo is gospel", owner, 1 Nov 2026). Take the remote's version and add only genuinely new local files.

**Why:** the owner edits global config on several machines; the remote holds the latest decisions, and a stale machine's leftovers must not overwrite them.

**How to apply:** `git pull --rebase` before committing in `~/.claude`; on conflict keep the remote side. Re-read `~/.claude/CLAUDE.md` after pulling, because routing rules may have changed.
