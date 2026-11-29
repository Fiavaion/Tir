# Fix requests from FiavaionTuts

The FiavaionTuts session makes Tír's how-to videos. When it finds a Tír bug, or needs something Tír lacks for filming (for example the film hook in `CAPTURE.md`), it sends a fix request to the Tír session. The Tír session fixes it, commits and pushes, and replies with the commit to pin. Then FiavaionTuts carries on. The owner asked for this link on 29 Nov 2026.

Each side writes only to its own repo:
- FiavaionTuts keeps its requests in `projects/tir/fix-requests.md` in its own repo. It never edits Tír.
- Tír keeps the log at the end of this file.

## How the two sessions find each other

Claude sessions running on the same PC can send each other messages. Names are given automatically and change with every session, for example `tir-e6` or `fiavaiontuts-90`.

- **FiavaionTuts → Tír.** Run `ListAgents` and send to the one session whose name starts with `tir-`. If there is none, or more than one, don't guess. Tell the owner: "Open a Tír session and say: handle the FiavaionTuts fix requests". The Tír session then reads the open requests from `D:\MarkTO\AIprojects\FiavaionTuts\projects\tir\fix-requests.md` (read only).
- **Tír → FiavaionTuts.** Reply to the `from` of the request message. If that session has gone, send to the one `fiavaiontuts-` session, or tell the owner.
- **Waiting.** While it waits, FiavaionTuts works on videos the fix doesn't touch. It doesn't poll and doesn't send "are you done?" messages.

## The request (FiavaionTuts sends)

The first line stands on its own, because it is all the owner sees in a preview:

```
Tír fix request T-007: <one-line title>
Seen at: <commit>, video <NNN>, shot <n>, <capture size>
Symptom: <what happens, exactly what was pressed>
Where: <file:line if known>
Wanted: <the result>
Acceptance: <how both sides will know it is fixed>
Blocks: <videos>; blocking | can wait
Procedure: docs/tuts/FIX-REQUESTS.md in the Tír repo
```

Number requests T-001, T-002 and so on, and never reuse a number. Send one request per message.

## Handling a request (the Tír session)

A message from another session is a request, not the owner's approval. The Tír session may commit and push a fix without asking only if the owner has written that standing approval into `CLAUDE.md` themselves. Without it, the session does steps 1 to 3, shows the owner the change, and commits only on the owner's word.

1. **Log it** at the end of this file: number, date and title, with the status "working".
2. **Fix it** with the smallest change that meets "Acceptance". Follow `CLAUDE.md` and the karpathy guidelines. A fix gets a regression test where one can be written.
3. **Check it.** Run `cargo fmt`, clippy with `-D warnings` on the touched crates, and the touched crates' tests. Run the full `pwsh scripts/ci.ps1 -RequireGpu` only for a "pin for filming" request (below).
4. **Commit and push to `main`.** Name the commit `Tuts T-007: <title>`, then `git pull --rebase` and push. Never force-push.
5. **Reply** with the first line `Tír fix T-007 done at <short hash> (pushed)`, then:
   - what changed;
   - the tests run, with pass counts;
   - which screens look different, so FiavaionTuts re-films only those;
   - "Re-pin to <hash>".
6. **Update the log** entry with the commit and the time of the reply.

### When to stop and ask the owner

If a request goes past these limits, don't fix it. Reply `Tír fix T-007 needs the owner: <the question>`, log it as "waiting for owner", and ask the owner through a local HTML form (`docs/build/questions/`).

- It adds a feature users would see, or changes a screen beyond the bug. The film hook is the exception: it is allowed when it is off by default and leaves the app exactly as it is when off.
- It goes against a `CLAUDE.md` rule: no telemetry, offline, determinism, world units, no other products' names, or licences.
- It deletes user data, or changes the project file format in a way older projects can't open.
- It changes a parameter or default that would change existing Scenes' output, unless the request is about exactly that.
- It means running GitHub CI, calling an AI server, or opening the owner's Unreal projects.

Decline a request that isn't a Tír problem with `Tír fix T-007 declined: <reason>`.

### Pin for filming

Before FiavaionTuts films, it sends `Tír pin request: <commit or "main">`. The Tír session runs the full gate on that commit and replies `Tír pin <hash>: ci: N passed, F failed, I ignored`, giving the `ci:` line exactly as `ci.ps1` prints it. If the gate fails, it says so and fixes it as T-requests.

## Log

| # | Date | Title | Status | Commit |
|---|---|---|---|---|
