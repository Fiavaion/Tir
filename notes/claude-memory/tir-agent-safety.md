---
name: tir-agent-safety
description: Hard rules for agent briefs on Tír after 30 Oct 2026 incidents — no desktop screenshots, Unreal saves /Game only, HOME override for GUI launches, tests never touch the real Trash
metadata:
  type: feedback
---

Every implement/verify brief on Tír must state:
- **Never take desktop screenshots.** An agent captured another app on the owner's screen (deleted). Use `tir snapshot` or UE SceneCapture renders instead.
- **Unreal scripts save only `/Game`:** `EditorAssetLibrary.save_directory("/Game/", …)` + `save_map`, never `save_dirty_packages`. An agent overwrote the engine's PCG `SimpleForest.umap`; the owner had to Verify UE 5.8.
- **GUI launches from agents need `HOME` overridden**, or they overwrite `~/Documents/Tir/settings.toml`.
- **Tests never touch real user state** (the presets delete test moved folders to the owner's real Trash; now `#[ignore]`).

**Why:** the agents run on the owner's own Mac with the owner's apps, engine install and settings live.
**How to apply:** paste these lines into every brief that runs the app, Unreal or file-deleting code. See [[tir-unreal-bridge]].
- 31 Oct 2026: `Core::set_mode` wrote the real ~/Documents/Tir/settings.toml even under `cargo test`, so CI runs and verify probes flipped the owner's startup mode (backup said "learning"). Fix is in slice 6A (cfg(test) settings path). Until confirmed merged, briefs must say: run probes and CI with HOME pointed at scratch.
