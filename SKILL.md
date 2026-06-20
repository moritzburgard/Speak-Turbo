---
name: speakturbo-tts
description: Give your agent the ability to speak to you real-time. Ultra-fast TTS, text-to-speech, voice synthesis, audio output with ~90ms latency. 8 built-in voices for instant voice responses.
---

# speakturbo — talk to your agent

Ultra-fast text-to-speech with ~90ms latency. 8 built-in voices.

## Usage

```bash
# Speak immediately (default voice: alba)
speakturbo "Hello world"

# Save to file (no playback)
speakturbo "Hello" -o output.wav

# Pick a voice
speakturbo "Hello" -v marius

# List voices
speakturbo --list-voices
```

## First run (cold start)

The **first call takes 2-5 seconds** while the daemon loads the ~100MB model. Subsequent calls are ~90ms to first sound.

```bash
# First call (slow — daemon starting)
speakturbo "Starting up"   # 2-5s

# Second call (fast — daemon warm)
speakturbo "Now I'm fast"  # ~90ms
```

## Voices

| Voice | Type |
|-------|------|
| `alba` | Female (default) |
| `marius` | Male |
| `javert` | Male |
| `jean` | Male |
| `fantine` | Female |
| `cosette` | Female |
| `eponine` | Female |
| `azelma` | Female |

## Troubleshooting

**No audio:**
```bash
curl http://127.0.0.1:7125/health
# Expect: {"status":"ready","voices":[...]}

# Kill and restart
pkill -f "daemon_streaming"
speakturbo "test"
```

**Output path not allowed:** Use `--allow-dir` or add to `~/.speakturbo/config` (one directory per line, `#` for comments).

## Architecture

```
speakturbo (Rust/Python CLI)
    │ HTTP :7125 (streaming)
    ▼
daemon (Python + pocket-tts)
    │ Model in memory, auto-shutdown 1hr idle
    ▼
Audio playback (afplay/rodio/aplay)
```

## When to use this vs `speak`

- **speakturbo**: ~90ms latency, 8 built-in voices, instant feedback
- **speak** (Chatterbox): voice cloning, emotion tags `[laugh]`, custom `.wav` voices, ~4-8s latency
