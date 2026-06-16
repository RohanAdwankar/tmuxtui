#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pillow>=10,<12",
# ]
# ///

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

import record

ROOT = Path("/work")
OUT = ROOT / "demo" / "out"
VIDEO = OUT / "alert-demo.mp4"
GIF = ROOT / "demo" / "alert-demo.gif"
VERIFY = OUT / "alert-demo-verification.txt"
CHECKS = OUT / "alert-frame-checks"


def seed_tmux(env: dict[str, str]) -> None:
    runner = Path("/tmp/b")
    runner.write_text(
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        "name=$1\n"
        "delay=$2\n"
        "printf 'docker build -t demo/%s:latest .\\n' \"$name\"\n"
        "printf '[+] loading Dockerfile and build context\\n'\n"
        "printf '[+] build running in background\\n'\n"
        "sleep \"$delay\"\n"
        "printf '[+] resolving base image for %s\\n' \"$name\"\n"
        "printf '[+] compiling layers for %s\\n' \"$name\"\n"
        "printf '[+] exporting image demo/%s:latest\\n' \"$name\"\n"
        "printf 'DONE demo/%s:latest\\n' \"$name\"\n"
    )
    os.chmod(runner, 0o755)

    record.tmux(env, "kill-server", check=False)
    record.tmux(env, "new-session", "-d", "-s", "builds", "-n", "start", "-c", "/work", "bash -i")
    record.tmux(env, "set-option", "-g", "pane-border-style", "fg=colour245")
    record.tmux(env, "set-option", "-g", "pane-active-border-style", "fg=colour34")
    record.tmux(env, "select-window", "-t", "builds:start")


def select_window(term: record.ScreenRecording, name: str) -> None:
    term.key("slash", pause=0.15)
    term.text(name, pause=0.025)
    term.key("Return", pause=0.35)


def type_build(term: record.ScreenRecording, name: str, seconds: int) -> None:
    select_window(term, name)
    term.key("Return", pause=0.4)
    term.text(f"/tmp/b {name} {seconds}", pause=0.02)
    term.key("Return", pause=0.9)
    leave_tmux(term)


def leave_tmux(term: record.ScreenRecording) -> None:
    term.key("ctrl+q", pause=0.15)
    record.tmux(term.env, "detach-client", check=False)
    term.hold(0.45)


def walk(term: record.ScreenRecording) -> None:
    h = term.hold
    h(1.2)

    # Make four build windows inside the builds session.
    term.key("o", pause=0.35)
    term.text("api", pause=0.035)
    term.key("Return", pause=0.55)
    for name in ["web", "worker", "docs"]:
        term.key("O", pause=0.35)
        term.text(name, pause=0.035)
        term.key("Return", pause=0.55)
    record.tmux(term.env, "kill-window", "-t", "builds:start", check=False)
    term.key("ctrl+r", pause=0.5)

    # Start staggered build commands. Each command prints startup lines while
    # attached, then stays quiet until its completion output triggers activity.
    type_build(term, "api", 11)
    type_build(term, "web", 16)
    type_build(term, "worker", 20)
    type_build(term, "docs", 24)

    # Watch completions arrive in tmuxtui, then move to each alert row and
    # open it long enough to see the completed Docker build log.
    term.key("g", "g", pause=0.35)
    select_window(term, "api")
    h(4.0)
    term.key("Return", pause=0.4)
    h(1.3)
    leave_tmux(term)

    term.key("j", pause=0.4)
    h(3.8)
    term.key("Return", pause=0.4)
    h(1.3)
    leave_tmux(term)

    term.key("j", pause=0.4)
    h(3.8)
    term.key("Return", pause=0.4)
    h(1.3)
    leave_tmux(term)

    term.key("j", pause=0.4)
    h(4.6)
    term.key("Return", pause=0.4)
    h(1.8)
    leave_tmux(term)


def verify_video(env: dict[str, str]) -> None:
    shutil.rmtree(CHECKS, ignore_errors=True)
    CHECKS.mkdir(parents=True, exist_ok=True)
    ffprobe = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,nb_frames,duration", "-of", "json", str(VIDEO)],
        check=True,
        text=True,
        capture_output=True,
    )
    subprocess.run(["ffmpeg", "-y", "-i", str(VIDEO), "-vf", "fps=1", str(CHECKS / "sample-%03d.png")], check=True, text=True, capture_output=True)
    samples = sorted(CHECKS.glob("sample-*.png"))
    stats = [record.image_stats(path) for path in samples]
    diffs = [record.frame_diff(left, right) for left, right in zip(samples, samples[1:])]
    moving = sum(diff > 0.35 for diff in diffs)
    panes = record.tmux(env, "list-panes", "-a", "-F", "#{window_name}:#{pane_id}").stdout.splitlines()
    captures = [record.tmux(env, "capture-pane", "-J", "-p", "-t", line.split(":", 1)[1]).stdout for line in panes]
    done_count = sum("DONE demo/" in capture for capture in captures)
    if len(samples) < 8 or moving < 4 or done_count < 4:
        raise RuntimeError("alert demo verification failed")
    VERIFY.write_text(
        "\n".join(
            [
                f"video={VIDEO}",
                f"ffprobe={json.dumps(json.loads(ffprobe.stdout), sort_keys=True)}",
                f"samples={len(samples)}",
                f"min_contrast={min(item['contrast'] for item in stats):.2f}",
                f"min_colors={min(item['colors'] for item in stats)}",
                f"moving_pairs={moving}/{len(diffs)}",
                f"done_count={done_count}",
                "",
            ]
        )
    )


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    record.VIDEO = VIDEO
    env = record.setup_env()
    binary = record.build_binary(env)
    seed_tmux(env)
    recording = record.ScreenRecording(binary, env)
    try:
        recording.start()
        walk(recording)
        recording.close()
        verify_video(env)
        record.export_gif(VIDEO, GIF)
    finally:
        recording.close()
        record.tmux(env, "kill-server", check=False)
    print(VIDEO)
    print(GIF)
    print(VERIFY)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"alert demo recording failed: {error}", file=sys.stderr)
        raise
