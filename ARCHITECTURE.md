# Architecture

| Crate | Job |
|---|---|
| `kc-core` | Project model, timeline maths, auto-zoom, camera and cursor motion, captions. Pure Rust, no OS or GPU. |
| `kc-capture` | Windows capture: screen/window (Windows Graphics Capture), audio (WASAPI), webcam, cursor and key telemetry. |
| `kc-render` | wgpu compositor, video decode, audio playback, transcription, export. |
| `kc-studio` | Runs a private copy of an app off-screen, drives it, records it. Demo scripts. |
| `kc-app` | The desktop app (egui). |
| `kc-cli` | Scripted recording and export, plus an MCP server for AI agents. |

Rules
- A project is a folder, `<name>.kustcast/`. Recordings are never modified; every effect is applied at render time.
- Timeline items use **source time**, so cuts and speed changes never move them off the footage.
- Preview and export both go through `Scene::frame` and `Compositor::render`, so they match.
- The OS cursor is never baked into the video. It is drawn from telemetry.
- Plain typing is never logged, only that typing happened. Shortcuts are logged.
- Nothing is uploaded. The only network use is the optional one-time speech model and ffmpeg download.
