# Tír

Tír is an open-source, node-based terrain generator written in Rust. It is built for students, on Apple Silicon Macs and Windows PCs. You shape a landscape with a few sliders, or open the node graph behind it to see and change how it is made. The terrain can be sent to an Unreal Engine 5.8 Landscape. Everything runs on your computer: no accounts, no telemetry, no internet needed.

![Alpine massif, one of the shipped Scenes](scenes/thumbs/alpine-massif.jpg)

## Install

On a Mac: open the `Tir-<version>-arm64.dmg` you were given and drag **Tír** onto **Applications**. The app is signed and notarised. It needs an Apple Silicon Mac.

On Windows there is no installer yet. Build from source (see below). Tír keeps its files in `Documents/Tir` on both systems.

## Command line

The `tir` tool builds and checks projects without the app.

```
tir recipes                      list Recipes
tir scenes                       list Scenes
tir new my.tir --recipe archipelago
tir new my.tir --scene caldera
tir build my.tir --res 2017 --out out
tir lesson-check my.tir
tir snapshot my.tir --out shot.png
```

Run `tir --help` for the rest (`push`, `pull`, `nodes`, `ask` and more).

## The assistant and Spark

The assistant can run on the college's own inference server ("Spark", an OpenAI-compatible gateway on a private Tailscale network), on a local Ollama model, or on the Claude API (testing and benchmarking only). You pick one in the Assistant settings; Tír never falls back from one to another.

Spark is configured outside Tír's settings so the key is never saved in a project or in `settings.toml`. Set `SPARK_BASE_URL` and `SPARK_API_KEY` in the environment, or copy `.env.example` to `.env` (git-ignored) next to the app or in the Tír folder. When they are present and no provider has been chosen, Spark is the default. `tir ai-test` says hello to the server and prints the result; the Assistant settings have the same Test connection button. If the server cannot be reached the message is "AI server unavailable", with a reminder to check Tailscale.

| Feature | Spark model (each is a setting) |
|---|---|
| Planning and building graphs | `chat` (fastest valid plans in the 2 Nov probe; `chat-think` is slower but more thorough) |
| Quick answers and the tutor | `chat` |
| Judging the render (one picture per request) | `chat` |
| Finding similar Scenes and Recipes | `embed`, then `rerank` |

Pictures work on `chat`, `chat-think` and `agent` only. `tir ai-index` brings the retrieval index up to date (it also updates itself when the Scenes change), `tir ai-eval` reports how often the right Scene is in the top 3 (word overlap against embeddings against embeddings plus rerank), and `tir ai-probe` times every model on a fixed brief. Parallel requests are a setting (default 8, never above the server's capacity).

## Guides

- [Getting started](docs/guide/getting-started.md): install, the start picker, sliders, the node graph, the assistant, DEM import and sending terrain to Unreal. For students.
- [Teacher's guide](docs/guide/teachers-guide.md): what Tír teaches, a session plan, lessons, classroom setup, assessment and troubleshooting.
- [Scene gallery](docs/guide/scenes.md): every Recipe and Scene with its picture and something to try.

Design documents: [PRD.md](PRD.md) and [RESEARCH.md](RESEARCH.md).

## Building from source

Install Rust with rustup; `rust-toolchain.toml` selects stable with rustfmt and clippy.

macOS (Apple Silicon):

```
cargo build --release          # target/release/tir-app and target/release/tir
scripts/ci.sh                  # fmt, clippy -D warnings, cargo deny and tests
scripts/package-mac.sh         # sign and build the DMG (set TIR_NOTARY_PROFILE to notarise)
```

Windows (x86_64, PowerShell 7, Visual Studio Build Tools): see [docs/build/WINDOWS.md](docs/build/WINDOWS.md).

```
cargo build --release
pwsh scripts/ci.ps1            # the same checks; -SkipSlow leaves out the slow river tests
```

GPU tests skip when no hardware GPU adapter is found.

## Licence

MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
