# r3akt-video

Live video shared by the R3AKT apps. LXMF carries only the news that a video exists; the video itself goes through a [MediaMTX](https://mediamtx.org) server over IP.

| Part | Feature | Used by |
|---|---|---|
| R3V/1 message: encode and decode, described in [r3v-video.md](../../docs/architecture/r3v-video.md) | none | Every app that sends or receives it |
| `StreamTracker`: when a stream has started or ended | none | The hub |
| `mediamtx`: control API client, live figures, setup check, playback, access answers, stream paths and addresses | `mediamtx` | The hub |

The crate knows no app, database or Reticulum library, so it does not tie an app to a Fabric version. The app stores the state, picks the recipients and sends the bytes.

## Use it from another repo

Pin a commit, as for the other shared R3AKT crates:

```toml
# An app that receives announcements, such as REM or R3AKT UAS
r3akt-video = { git = "https://github.com/FreeTAKTeam/R3AKT.git", rev = "<commit>" }

# The hub, which also controls MediaMTX
r3akt-video = { git = "https://github.com/FreeTAKTeam/R3AKT.git", rev = "<commit>", features = ["mediamtx"] }
```

Without features the crate needs only `rmpv` and `thiserror`. With `mediamtx` it also needs an HTTP client and the system's TLS library. The minimum Rust version is 1.89.

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo test --workspace --all-features
```
