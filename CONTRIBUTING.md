# Contributing

Read [ARCHITECTURE.md](ARCHITECTURE.md) first; it is one page.

```powershell
cargo run -p kc-app
cargo test -p kc-core
cargo test --workspace   # needs a desktop session, a GPU and ffmpeg
```

If `link.exe` fails with LNK1104, the folder path is too long. Set `CARGO_TARGET_DIR` to somewhere short such as `C:\t`.

Please don't paste code from Recordly, Cap or OpenScreen. Their licences differ from this one.
