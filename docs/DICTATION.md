# Dictation mode

Goal: a Whisper-Flow-style dictation surface in HARU. Press the shortcut,
speak, stop, and the transcript lands at the caret in the composer. Live
partials appear as inline ghost text while you speak. Nothing is sent to the
agent until the user presses Send.

**Status: two local engines behind one contract.** HARU prefers **Hex** when it
is installed and falls back to the **built-in Parakeet** engine otherwise. Both
run entirely on this device; there is no cloud fallback and no Web Speech path.
whisper.cpp was removed as an engine; an old install on disk is left alone and
offered for explicit cleanup.

## Engines

| | Hex | Built-in Parakeet |
|---|---|---|
| What | Separately installed local speech app (MIT), driven as `hex service --embedded` | `nvidia/parakeet-unified-en-0.6b` int8 NeMo transducer through pinned sherpa-onnx, loaded in-process |
| Default | Preferred when the executable is found | Fallback, always offered |
| Models | Managed by Hex (`hex model list`, “Manage in Hex”) | HARU's own pinned ~478 MiB download |
| Partial transcripts | HARU VAD windows sent to `POST /transcriptions` | Same window design |
| True streaming | Not through the embedded service (see limitations) | No (offline ONNX export) |

The engine choice, an optional Hex executable override and the Hex model id are
stored in `~/.haru/dictation/hex.json`. `auto` (the default) means Hex when its
executable is found, built-in otherwise. The existing `dictation_*` values
(partials, ghost text, microphone, shortcut) stay in `~/.haru/config.toml`.

### Hex discovery

In order: the configured path, `%APPDATA%\hex\bin\hex.com`, the newest
`%APPDATA%\hex\versions\<version>\hex.exe`, then `hex.com` / `hex.exe` / `hex`
on `PATH`. (Other platforms use Hex's own per-user data directory and `hex`.)
Nothing is downloaded or launched just to answer a status check.

### Hex protocol (API 2)

Researched from `anomalyco/hex`'s `sdk/typescript` and
`docs/specs/local-transcription-service.md`; no Hex source is copied into HARU.

`hex service --embedded` is spawned with piped stdin/stdout. It binds
`127.0.0.1:0` and writes exactly one JSON line:

```json
{"type":"ready","url":"http://127.0.0.1:<port>","token":"…","apiVersion":"2","pid":12345}
```

The bearer token is used from memory only and never logged or serialized. The
child's stdin is the lifetime lease: HARU keeps it open while dictating and
closes it for a clean shutdown (Hex force-exits after a five-second grace
period). The routes HARU uses:

| Route | Purpose |
|---|---|
| `GET /models` | Model catalog with `installed` / `verified` |
| `POST /models/{id}/prepare?language=en` | SSE progress; ends with `{"type":"ok"}` |
| `POST /transcriptions?model=<id>&language=en` | WAV body in, `{transcript, durationMs}` out |

`/streams` exists in the full Hex app but **not** in the embedded helper (its
`/capabilities` reports `streams: false`), so HARU uses the completed-WAV
route for both windows and the final utterance. Model ids are Hex's catalog
ids, e.g. `parakeet_unified_en`, `parakeet_v3`, `orukeet`, `qwen3_asr06_b`.
The default is `parakeet_unified_en`; the settings card lists installed models.

HARU never calls `prepare` for a model Hex reports as not installed, so a
transcription can never silently start a multi-gigabyte download.

## Built-in Parakeet model

| | |
|---|---|
| Model | NVIDIA Parakeet Unified EN 0.6B (RNNT, English, punctuation + casing) |
| Runtime | sherpa-onnx 2.0.3, Windows x64 (C API DLL loaded in-process) |
| Quantization | int8 (`encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`) |
| Download | ~478 MiB compressed archive / ~632 MiB installed |
| License | NVIDIA Open Model License (commercial use allowed); sherpa-onnx is Apache-2.0 |

Everything is hash-pinned:

| Artifact | Bytes | SHA-256 |
|---|---|---|
| runtime archive | 30,850,705 | `e1536db1…ac43fc` |
| model archive | 501,350,460 | `99f63605…a76e150` |
| `encoder.int8.onnx` | 654,040,552 | `6716910b…577e0` |
| `decoder.int8.onnx` | 7,257,753 | `a5e22339…98fe6` |
| `joiner.int8.onnx` | 1,735,860 | `869f43f7…40f8a` |
| `tokens.txt` | 8,952 | `dc0b4584…188ff` |

The full digests live in `apps/desktop/src-tauri/src/dictation.rs`. Files are
verified while extracting; a mismatch deletes the file and fails the install.

## Architecture

- **Capture** stays in the webview: same-origin `AudioWorklet`
  (`public/dictation-capture.worklet.js`) with the bounded `ScriptProcessor`
  fallback, resampled to 16 kHz mono by a stateful linear resampler. One take
  is capped at 60 s and lives in memory.
- **VAD + segmentation** (`components/dictation/dictationLive.ts`): an energy
  gate with an adaptive noise floor, a 400 ms hangover and a 60 ms onset.
  Speech windows are 2 s with 250 ms overlap (1.75 s hop), speech-gated, with
  a tail window ending at the speech pause and a 5 s bounded sliding buffer.
- **Hex inference** (`src-tauri/src/dictation/hex.rs`): one embedded service
  per app, kept warm, one request at a time. Partials never wait (a busy
  engine drops the window; the hook keeps only the newest); the final pass
  waits. Requests are cancellable, have bounded timeouts, and a crashed
  helper is restarted once. The PCM16 window is wrapped in a 44-byte WAV
  header in Rust; the webview still sends raw PCM.
- **Parakeet inference** (`src-tauri/src/dictation.rs` + `dictation/sherpa.rs`):
  the sherpa-onnx C API DLL is loaded once with `libloading`; the offline
  recognizer (encoder, decoder, joiner sessions + frontend + greedy RNN-T
  decode) is created once behind a `OnceLock<Mutex<…>>` and reused. One
  inference runs at a time; a newer window replaces the pending one.
- **Warmup**: one warm pass at app setup (when installed) and on mic
  hover/focus. Single-flight, bounded, non-fatal. The UI shows a quiet
  “Preparing dictation…” instead of blocking.
- **Partials** are stabilized by suffix/prefix token overlap: the unstable tail
  of the previous hypothesis is replaced, never duplicated. Updates are
  throttled to ~10 fps and stale takes are dropped. The ghost is decorative
  (`aria-hidden`) and hides during IME composition or when the caret is not at
  the end of the draft.
- **Final pass**: on stop, the open partial is discarded, one pass runs over
  the complete utterance, and the text is inserted at the caret exactly once.
  The ghost is never persisted. `Esc` cancels and discards everything.

No audio is written to disk: PCM goes straight to the engine (WAV bytes in
memory for Hex, float samples for the C API). Hex's own model files belong to
the user's Hex installation; HARU only writes its pinned Parakeet downloads and
`hex.json` preferences.

## Measured on this machine

Windows 11, AMD Ryzen 7 5800H (8C/16T, 4 threads used), int8 CPU build, 16 kHz
mono synthetic TTS fixtures (no microphone, no user data):

| Measurement | Result |
|---|---|
| Warmup (create recognizer + 1 s silence) | **4.14 s** |
| 2 s window decode (warm) | **168–181 ms**, median **175 ms** (RTF ≈ 0.088) |
| 5.53 s utterance final pass (warm) | **411–460 ms** (RTF ≈ 0.074–0.083) |

Hex latency depends on the installed model and hardware; HARU does not claim a
number for it. The one-time Parakeet warmup is the cost of loading the 654 MB
encoder; it is paid at app start, not per window. These are CPU numbers on this
machine, not a guarantee.

## Backend commands

- `dictation_status()` → active engine, presence, pinned version, paths,
  `reason` (`runtime_missing`, `model_missing`, `model_invalid`,
  `unsupported_platform`, `hex_missing`), engine choice and persisted
  settings. Never reads a renderer-supplied path.
- `dictation_setup()` / `dictation_update()` / `dictation_remove()` →
  explicit Parakeet install, repair and remove with
  `dictation.setup.progress` events.
- `dictation_remove_legacy_whisper()` → explicit cleanup of an old
  whisper.cpp install (never automatic).
- `dictation_save_settings()` → partial toggle, ghost-text toggle, mic device,
  shortcut, engine choice, Hex path and Hex model; stored as described above.
- `dictation_hex_models()` → `hex --version` plus `hex model list --json` for
  the settings card (installed models, sizes, languages).
- `dictation_hex_manage()` → opens Hex's model manager (`hex window show
  models`, starting Hex first when needed). Models are installed only there.
- `dictation_warm()` → single-flight warmup of the active engine, returns
  `{ warmed, warmup_ms }`.
- `dictation_transcribe(pcmBase64, sampleRate)` → one final pass.
- `dictation_partial(pcmBase64, sampleRate, seq, take)` → one window; emits
  `dictation.partial` and returns the same payload. A busy engine returns
  `dropped: true` instead of queueing.
- `dictation_cancel()` → cancels the current pass. The in-process Parakeet
  decoder is not preemptible mid-decode (checked before and after); the Hex
  request is aborted by dropping its HTTP future. The frontend also discards
  by take id.
- `dictation_attach_permissions()` → the WebView2 microphone shim.

## Settings

Settings → Agent → Dictation and the mic popover (right-click the mic) share
one panel: engine picker (Hex / Built-in Parakeet), Hex path override and
model list with “Manage in Hex”, the Parakeet card with install/update/remove
(remove asks for confirmation), partial-transcription toggle, ghost-text
toggle, microphone picker, shortcut, legacy whisper cleanup and the privacy
line.

## Attribution

Hex is MIT-licensed, © 2026 Christopher Langton. It is an external engine:
HARU neither vendors nor redistributes its code. See `THIRD-PARTY-NOTICES.md`.

## Known limitations

- The embedded Hex helper exposes no `/streams`, so Hex partials are
  overlapping VAD windows re-transcribed from scratch (the same design as the
  built-in engine), not the app's live streaming path. They can repeat or
  revise words at a window boundary; stabilization hides most of it and the
  final pass replaces it.
- Cancelling a Hex request drops the HTTP connection, but native inference may
  finish internally before Hex notices. The result is never delivered.
- Hex must be installed separately; HARU never downloads or updates it. A
  Windows console shim (`hex.com`) forwards to `hex.exe`, so the handshake pid
  is not required to equal the spawned shim's pid (the handshake still arrives
  only over HARU's own child pipe).
- The Parakeet ONNX export is offline-only; each window pays the full encoder
  pass. With 4 threads a 2 s window is ~175 ms on the reference CPU; a slower
  machine drops windows instead of queueing them.
- `dictation_cancel()` cannot interrupt a Parakeet decode already inside the C
  API.
- Automatic Parakeet runtime/model setup is Windows x64 only. macOS capture
  works but needs manual placement; Linux capture stays gated until a
  WebKitGTK media handler exists.
- The Rust `ort` + hand-written mel/RNN-T path was evaluated and not shipped:
  the in-process C API already keeps sessions warm with the official frontend
  and decode, and the hand-written decoder could not be verified against the
  pinned export in this environment.
