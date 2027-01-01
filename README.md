<img src="docs/icon.svg" width="96" alt="">

# Kustcast

A free, open-source screen recorder for Windows that makes product demos and tutorials look edited. It zooms in as you click, smooths your cursor, and exports a finished video. Everything runs on your PC: no account, no watermark, no uploads. Written in Rust.

![A demo recorded, zoomed and exported by Kustcast from a script](docs/demo.gif)

*This clip was made by Kustcast from [a short script](examples/demos/add-task.json). Nobody touched the mouse.*

## What it does

**Record** a screen, window or area, with microphone, system audio and webcam on separate tracks. Pause, drop zoom markers with a hotkey, and recover the recording if something crashes.

**Automatic zoom** starts just before each click so it arrives with it, keeps what you're using in frame, pans between nearby clicks, and eases back out at the end. Every zoom can be dragged, pinned, resized or switched off.

**Cursor** smoothing that still lands exactly on every click. 7 cursor styles, 7 click effects, trails, spotlight, click sounds, and shortcuts shown as keycaps.

**Edit** on a timeline: cut, split, change speed, remove silence, and speed through idle stretches. Add text, arrows, boxes, highlights, blur and pixelation that stay attached to the content. Captions are transcribed on your PC, or imported from SRT.

**Style** with backgrounds, window frames, shadows, 3D tilt, motion blur and webcam shapes, for wide, square or vertical video. Save your own looks.

**Export** MP4 (H.264, HEVC, AV1) up to 4K60 with hardware encoding, GIF, or transparent WebM and ProRes 4444. The screen and webcam can be exported as separate files.

![The editor](docs/editor.png)

## App studio: record a hidden copy of an app

Give Kustcast a website or a program. It opens a private copy off-screen, and you control it from inside Kustcast without using your own mouse or keyboard, so you can keep working. You can also write the demo as a script and re-record it whenever your product changes.

![App studio](docs/studio.png)

| Works | Doesn't work yet |
|---|---|
| Websites (needs Chrome, Edge or Brave) | WPF apps |
| Electron apps (tested with VS Code) | Microsoft Store apps |
| Classic Windows apps | Apps that allow one copy, while yours is open |

Apps that don't work here can still be recorded as a normal window.

## Let an AI agent record it

`kustcast-cli` includes an MCP server, so any AI tool that supports MCP can look at your app, write a demo and record it. Add this to its MCP settings:

```json
{ "mcpServers": { "kustcast": { "command": "C:\\path\\to\\kustcast-cli.exe", "args": ["mcp"] } } }
```

Or run a script yourself:

```powershell
kustcast-cli demo examples/demos/add-task.json -o demo.mp4
```

`kustcast-cli schema` explains the script format.

## Install

You need Windows 10 (2004) or later, and ffmpeg:

```powershell
winget install Gyan.FFmpeg
```

Then download Kustcast from [Releases](https://github.com/kustbots/kustcast/releases). The program isn't code-signed, so Windows SmartScreen may warn you the first time.

Or build it with [Rust](https://rustup.rs) and the Visual Studio C++ build tools:

```powershell
cargo build --release -p kc-app -p kc-cli
```

## Privacy

- Recordings stay in `Videos\Kustcast`. Nothing is uploaded and there is no telemetry.
- What you type is never saved, only that you were typing. Shortcuts such as Ctrl+S are saved so they can be shown.
- The one download is the speech model for captions (about 190 MB), and Kustcast asks first.

## Known limits

This is an early release.

- Tested on one PC: Windows 11 with an AMD graphics card. NVIDIA and Intel encoding is written but untested.
- Webcam recording hasn't been tested with a physical camera.
- Menus that open as separate windows are missing from window recordings. Turn on *Include menus and pop-ups*, or record an area.
- Input to programs running as administrator isn't seen, so those clicks don't zoom.
- App studio shares your clipboard, and some programs may briefly take focus when their hidden copy starts.
- Windows only.

Bug reports are very welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

## Licence

[MIT](LICENSE). Kustcast is its own code, not a fork, and isn't affiliated with Recordly or Screen Studio.
