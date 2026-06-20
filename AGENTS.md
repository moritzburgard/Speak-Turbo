# AGENTS.md

Guidance for AI agents working on this codebase.

## Project Structure

```
speakturbo/                # Python daemon
├── daemon_streaming.py    # FastAPI server (port 7125)
├── cli.py                 # Python CLI fallback
└── tests/                 # pytest tests

speakturbo-cli/            # Rust CLI (primary interface, ~1ms startup)
├── Cargo.toml
└── src/main.rs
```

## Key Architecture

```
User → speakturbo (CLI) → HTTP GET /tts?text=...&voice=... → daemon (port 7125)
```

- Single daemon on `127.0.0.1:7125`, auto-shutdown after 1hr idle
- Rust CLI for ~1ms startup (vs Python's ~100ms interpreter overhead)
- Streaming HTTP response: playback starts before generation finishes

## API

- `GET /health` → `{"status":"ready","voices":[...]}`
- `GET /tts?text=Hello&voice=alba` → streaming `audio/wav`

## Development

```bash
# Python daemon
pip install -e .
python -m speakturbo.daemon_streaming

# Rust CLI
cd speakturbo-cli && cargo build --release
./target/release/speakturbo "test"

# Tests
uv run pytest speakturbo/tests/ -v
```

## Common tasks

- **Add a voice**: Add name to `VOICES` list in `daemon_streaming.py` (voices come from pocket-tts)
- **Change port**: Update `DAEMON_URL` in `main.rs`, `DAEMON_PORT` in `cli.py`, and port in `daemon_streaming.py`
- **Reduce latency**: bottleneck is pocket-tts generation (~40ms/frame); CLI/daemon overhead <10ms

## Design Decisions

1. Daemon architecture: model loading is slow (~3s), keep resident
2. Rust CLI: Python startup adds 100ms, Rust adds ~1ms
3. HTTP streaming: start playback before generation completes
4. Auto-shutdown: free memory after 1hr idle
5. No voice cloning: simplicity; use `speak` (Chatterbox) for that
6. Localhost-only: DNS rebinding protection middleware
7. Output path allowlist: restricted to `/tmp`, `$PWD`, `~/.speakturbo/`; `--allow-dir` or `~/.speakturbo/config` for overrides

## Voice state safety

The daemon deep-copies the cached voice state before each `/tts` request (`copy.deepcopy`). pocket-tts also copies internally (`copy_state=True` by default). Both safeguards prevent state mutation from leaking between requests.
