#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pillow>=10,<12",
# ]
# ///

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path

import record
from PIL import Image

ROOT = Path("/work")
OUT = ROOT / "demo" / "out"
VIDEO = OUT / "move-scroll-demo.mp4"
GIF = ROOT / "demo" / "move-scroll-demo.gif"
VERIFY = OUT / "move-scroll-demo-verification.txt"
CHECKS = OUT / "move-scroll-frame-checks"


def seed_tmux(env: dict[str, str]) -> None:
    record.tmux(env, "kill-server", check=False)
    record.tmux(env, "new-session", "-d", "-s", "move", "-n", "alpha", "-c", "/work", "bash -lc 'printf \"alpha window\\n\"; exec bash -i'")
    for name in ["beta", "gamma"]:
        record.tmux(env, "new-window", "-d", "-t", "move", "-n", name, "-c", "/work", f"bash -lc 'printf \"{name} window\\n\"; exec bash -i'")
    record.tmux(env, "new-session", "-d", "-s", "scroll", "-n", "item-01", "-c", "/work", "bash -lc 'printf \"item 01\\n\"; exec bash -i'")
    for index in range(2, 43):
        name = f"item-{index:02d}"
        record.tmux(env, "new-window", "-d", "-t", "scroll", "-n", name, "-c", "/work", f"bash -lc 'printf \"{name}\\n\"; exec bash -i'")
    record.tmux(env, "set-option", "-g", "pane-border-style", "fg=colour245")
    record.tmux(env, "set-option", "-g", "pane-active-border-style", "fg=colour34")
    record.tmux(env, "select-window", "-t", "move:alpha")


def search(term: record.ScreenRecording, value: str) -> None:
    term.key("slash", pause=0.15)
    term.text(value, pause=0.025)
    term.key("Return", pause=0.45)


def walk(term: record.ScreenRecording) -> None:
    h = term.hold
    h(1.2)

    # Grab alpha and move it below beta and gamma without changing its type.
    search(term, "alpha")
    h(0.8)
    term.key("m", pause=0.5)
    h(0.7)
    term.key("j", pause=0.55)
    h(0.8)
    term.key("j", pause=0.55)
    h(0.8)
    term.key("Return", pause=0.7)
    h(1.0)

    # Move to the long session and press j one row at a time so the sidebar
    # scroll behavior is visible when the selection passes the viewport.
    search(term, "scroll")
    h(0.8)
    for _ in range(38):
        term.key("j", pause=0.16)
    h(1.8)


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
    sidebar_green = visible_sidebar_green(samples[-1]) if samples else 0
    move_order = record.tmux(env, "list-windows", "-t", "move", "-F", "#{window_name}").stdout.splitlines()
    scroll_count = len(record.tmux(env, "list-windows", "-t", "scroll", "-F", "#{window_name}").stdout.splitlines())
    report = (
        "\n".join(
            [
                f"video={VIDEO}",
                f"ffprobe={json.dumps(json.loads(ffprobe.stdout), sort_keys=True)}",
                f"samples={len(samples)}",
                f"min_contrast={min(item['contrast'] for item in stats):.2f}",
                f"min_colors={min(item['colors'] for item in stats)}",
                f"moving_pairs={moving}/{len(diffs)}",
                f"sidebar_green_pixels={sidebar_green}",
                f"move_order={','.join(move_order)}",
                f"scroll_windows={scroll_count}",
                "",
            ]
        )
    )
    VERIFY.write_text(report)
    if move_order != ["beta", "gamma", "alpha"] or scroll_count != 42 or len(samples) < 8 or moving < 2 or sidebar_green < 50:
        raise RuntimeError("move/scroll demo verification failed")


def visible_sidebar_green(path: Path) -> int:
    image = Image.open(path).convert("RGB")
    width, height = image.size
    sidebar_width = max(1, width // 10)
    count = 0
    for y in range(height):
        for x in range(sidebar_width):
            red, green, blue = image.getpixel((x, y))
            if green > 100 and red < 80 and blue < 80:
                count += 1
    return count


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    record.VIDEO = VIDEO
    env = record.setup_env()
    env["TMUXTUI_DEMO_GEOMETRY"] = "120x30+0+0"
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
        print(f"move/scroll demo recording failed: {error}", file=sys.stderr)
        raise
