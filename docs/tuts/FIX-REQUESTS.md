# Fix requests from FiavaionTuts

The FiavaionTuts session makes Tír's how-to videos. When it finds a Tír bug, or needs something Tír lacks for filming (for example the film hook in `CAPTURE.md`), it sends a fix request to the Tír session. The owner asked for this link on 29 Nov 2026.

The procedure is the `fix-loop` skill in `~/.claude/skills/fix-loop/SKILL.md` (Rassel). It covers finding the other session, the request and reply formats, and the default limits. This file adds what applies only to Tír:

- **Who and where.**
  - Requests come from a `fiavaiontuts-…` session and are numbered `T-001`, `T-002` and so on.
  - FiavaionTuts records them in its own repo, in `projects/tir/fix-requests.md`. Read that file to pick up requests when none arrived by message.
  - Tír logs them here, at the end of this file.
- **Approval.** A message from another session is a request, not the owner's approval. Commit and push without asking only if the owner has written that standing approval into Tír's `CLAUDE.md` themselves. Without it, fix and check the change, show it to the owner, and commit on their word.
- **Checks for a fix.**
  - `cargo fmt`.
  - Clippy with `-D warnings` on the crates you touched.
  - The tests of the crates you touched.
  - A regression test where one can be written.
- **Pin request.** For a pin request, run `pwsh scripts/ci.ps1 -RequireGpu` and reply with its `ci:` line exactly.
- **Commit.** Commits are named `Tuts T-007: <title>`. Push to `main` after `git pull --rebase`, and never force-push.
- **The film hook (T-001 is likely to be it).** It may be built without asking first, on two conditions:
  - it is off by default;
  - when it is off, the app behaves exactly as it does now: no changes to the interface, the files or the output.
- **Ask the owner first** about anything that would go against a `CLAUDE.md` rule:
  - no telemetry, and fully offline;
  - determinism;
  - world units in parameters;
  - no other terrain products' names in the interface;
  - the licences.

  The same goes for anything that changes an existing Scene's output, calls an AI server, opens the owner's Unreal projects, or runs GitHub CI. Ask through a local HTML form in `docs/build/questions/`.

## Log

| # | Date | Title | Status | Commit |
|---|---|---|---|---|
