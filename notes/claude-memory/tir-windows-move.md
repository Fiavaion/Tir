---
name: tir-windows-move
description: 1 Nov 2026 owner decision: final Mac pass, then Tír development moves to a Windows PC; GitHub remote Fiavaion/Tir (private)
metadata:
  type: project
---
On 1 Nov 2026 the owner declared this the final development pass on the Mac. After it, Tír development moves to a Windows PC. They want a good Windows starting point so they are not bouncing between machines.

Remote: https://github.com/Fiavaion/Tir. It is private, and was empty on 1 Nov. The owner gave it for the hand-over push, so pushing to it is approved. Earlier sessions were local-only.

Mac pass scope: Path Wander, the review follow-ups, Windows readiness (home folder, memory check, cross-check, Windows CI, ci.ps1, .gitattributes), M6 hardening (soak, accessibility), then a Windows hand-over doc and 000_start.md via /transfer.

**Why:** the owner's main dev machine is becoming the Windows PC. Mac-only steps (notarisation, Metal/M5 GPU parity) stay on the Mac.

PC layout (arrived 2 Nov 2026): clone at `D:\AIprojects\Tir`. UE 5.8.4 is at `D:\Program Files\Epic Games\UE_5.8`, not the `C:\` default the docs assume (an older UE_5.5 sits on `C:\`). PowerShell 7 is the Store/MSIX build, so call it as `pwsh` or `%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe`, never `C:\Program Files\PowerShell\7`.

**How to apply:** write PC-side notes for a Windows-only environment (PowerShell, `%USERPROFILE%`, UE 5.8 Windows paths), not Mac commands. See [[tir-unreal-bridge]], [[tir-agent-safety]].
