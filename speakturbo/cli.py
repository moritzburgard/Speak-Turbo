#!/usr/bin/env python3
"""
speakturbo CLI — Ultra-fast text-to-speech

Usage:
    speakturbo "Hello world"              # Play audio
    speakturbo "Hello" -o output.wav      # Save to file
    speakturbo "Hello" -v marius          # Use different voice
    speakturbo --list-voices              # List available voices
    echo "Hello" | speakturbo             # Read from stdin
"""

import argparse
import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import requests

__version__ = "0.1.0"

DAEMON_HOST = "127.0.0.1"
DAEMON_PORT = 7125
DAEMON_URL = f"http://{DAEMON_HOST}:{DAEMON_PORT}"
PID_FILE = Path.home() / ".speakturbo" / "daemon.pid"

VOICES = ["alba", "marius", "javert", "jean", "fantine", "cosette", "eponine", "azelma"]

# Default allowed directories for -o output
DEFAULT_ALLOWED_DIRS = ["/tmp", "/var/tmp"]


def is_daemon_running() -> bool:
    try:
        r = requests.get(f"{DAEMON_URL}/health", timeout=2)
        return r.status_code == 200
    except requests.exceptions.RequestException:
        return False


def start_daemon():
    if is_daemon_running():
        return True

    print("Starting speakturbo daemon...", file=sys.stderr)
    daemon_script = Path(__file__).parent / "daemon_streaming.py"
    log_file = Path("/tmp") / "speakturbo.log"

    with open(log_file, "a") as log:
        proc = subprocess.Popen(
            [sys.executable, str(daemon_script)],
            stdout=log,
            stderr=log,
            start_new_session=True,
        )

    PID_FILE.parent.mkdir(parents=True, exist_ok=True)
    PID_FILE.write_text(str(proc.pid))

    # Wait up to 10s for daemon to be ready
    for _ in range(100):
        if is_daemon_running():
            print("Daemon ready.", file=sys.stderr)
            return True
        time.sleep(0.1)

    print("Warning: Daemon may not have started correctly.", file=sys.stderr)
    return False


def stop_daemon():
    if PID_FILE.exists():
        try:
            pid = int(PID_FILE.read_text().strip())
            os.kill(pid, signal.SIGTERM)
            PID_FILE.unlink()
            print("Daemon stopped.")
        except (ValueError, ProcessLookupError):
            PID_FILE.unlink()


def daemon_status():
    if is_daemon_running():
        try:
            r = requests.get(f"{DAEMON_URL}/health", timeout=2)
            data = r.json()
            print(f"Daemon: running")
            print(f"Voices: {', '.join(data.get('voices', []))}")
        except Exception as e:
            print(f"Daemon: running (health check failed: {e})")
    else:
        print("Daemon: not running")


def list_voices():
    print("Available voices:")
    for v in VOICES:
        print(f"  - {v}")


def load_allowed_dirs():
    config = Path.home() / ".speakturbo" / "config"
    dirs = []
    if config.exists():
        for line in config.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith("#"):
                expanded = os.path.expanduser(line)
                if os.path.isabs(expanded):
                    dirs.append(expanded)
    return dirs


def validate_output_path(output, extra_allowed=None):
    resolved = os.path.realpath(os.path.expanduser(output))

    allowed = list(DEFAULT_ALLOWED_DIRS)
    allowed.append(os.getcwd())
    allowed.append(str(Path.home() / ".speakturbo"))
    allowed.extend(load_allowed_dirs())
    if extra_allowed:
        allowed.extend(extra_allowed)

    allowed = [os.path.realpath(os.path.expanduser(d)) for d in allowed]

    for d in allowed:
        if resolved.startswith(d + os.sep) or resolved == d:
            return resolved

    parent = os.path.dirname(resolved)
    print(
        f"Error: Output path is outside allowed directories.\n"
        f"  Path: {resolved}\n"
        f"\nAllowed directories:\n"
        + "\n".join(f"    {d}" for d in sorted(set(allowed))) +
        f"\n\nFix: use --allow-dir {parent} to allow this path,\n"
        f"or add it to ~/.speakturbo/config for permanent access.",
        file=sys.stderr,
    )
    sys.exit(1)


def play_audio_file(path: str):
    """Play a WAV file. Tries afplay (macOS) then aplay (Linux)."""
    try:
        subprocess.run(["afplay", path], check=True, timeout=120)
        return
    except FileNotFoundError:
        pass
    try:
        subprocess.run(["aplay", path], check=True, timeout=120)
    except FileNotFoundError:
        print(f"Audio saved to: {path}", file=sys.stderr)
        print("Install afplay (macOS) or aplay (Linux) to play audio.", file=sys.stderr)


def generate_speech(text, voice="alba", output=None, play=True, allowed_dirs=None):
    if not is_daemon_running() and not start_daemon():
        print("Error: Could not start daemon.", file=sys.stderr)
        sys.exit(1)

    if voice not in VOICES:
        print(f"Error: Invalid voice '{voice}'. Available: {', '.join(VOICES)}", file=sys.stderr)
        sys.exit(1)

    text = text.strip()
    if not text:
        print("Error: Text cannot be empty.", file=sys.stderr)
        sys.exit(1)

    if output:
        output = validate_output_path(output, extra_allowed=allowed_dirs)

    try:
        resp = requests.get(
            f"{DAEMON_URL}/tts",
            params={"text": text, "voice": voice},
            stream=True,
            timeout=60,
        )
        resp.raise_for_status()
    except requests.exceptions.HTTPError as e:
        print(f"Error: {e}", file=sys.stderr)
        if e.response is not None and e.response.status_code == 400:
            try:
                detail = e.response.json().get("detail", "")
                if detail:
                    print(f"  {detail}", file=sys.stderr)
            except Exception:
                pass
        sys.exit(1)
    except requests.exceptions.RequestException as e:
        print(f"Error: Could not connect to daemon: {e}", file=sys.stderr)
        sys.exit(1)

    if output:
        with open(output, "wb") as f:
            for chunk in resp.iter_content(chunk_size=4096):
                f.write(chunk)
        print(f"Saved: {output}", file=sys.stderr)
    elif play:
        tmp = tempfile.NamedTemporaryFile(suffix=".wav", delete=False)
        tmp_path = tmp.name
        for chunk in resp.iter_content(chunk_size=4096):
            tmp.write(chunk)
        tmp.close()
        play_audio_file(tmp_path)
        try:
            os.unlink(tmp_path)
        except Exception:
            pass


def main():
    parser = argparse.ArgumentParser(
        description="speakturbo — Ultra-fast text-to-speech",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("text", nargs="?", help="Text to speak")
    parser.add_argument("-v", "--voice", default="alba", help="Voice (default: alba)")
    parser.add_argument("-o", "--output", help="Output WAV file path")
    parser.add_argument("--allow-dir", action="append", default=None, help="Allow output directory (repeatable)")
    parser.add_argument("--no-play", action="store_true", help="Don't play audio (use with -o)")
    parser.add_argument("--list-voices", action="store_true", help="List available voices")
    parser.add_argument("--version", action="version", version=f"speakturbo {__version__}")
    parser.add_argument("--daemon-start", action="store_true", help="Start daemon")
    parser.add_argument("--daemon-stop", action="store_true", help="Stop daemon")
    parser.add_argument("--daemon-status", action="store_true", help="Check daemon status")
    parser.add_argument("-q", "--quiet", action="store_true", help="Suppress status messages")

    args = parser.parse_args()

    if args.daemon_start:
        start_daemon()
        return
    if args.daemon_stop:
        stop_daemon()
        return
    if args.daemon_status:
        daemon_status()
        return
    if args.list_voices:
        list_voices()
        return

    text = args.text
    if text is None:
        if not sys.stdin.isatty():
            text = sys.stdin.read()
        else:
            parser.print_help()
            sys.exit(1)

    generate_speech(
        text=text,
        voice=args.voice,
        output=args.output,
        play=not args.no_play,
        allowed_dirs=args.allow_dir,
    )


if __name__ == "__main__":
    main()
