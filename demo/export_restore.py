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

ROOT = Path("/work")
OUT = ROOT / "demo" / "out"
VIDEO = OUT / "export-restore-demo.mp4"
GIF = ROOT / "demo" / "export-restore-demo.gif"
EXPORT = OUT / "export.txt"
VERIFY = OUT / "export-restore-verification.txt"
CHECKS = OUT / "export-restore-frame-checks"


def seed_tmux(env: dict[str, str]) -> None:
    record.tmux(env, "kill-server", check=False)
    record.tmux(env, "new-session", "-d", "-s", "project", "-n", "notes", "-c", "/work", "bash -lc 'printf \"job notes\\nnext: restore this pane\\n\"; exec bash -i'")
    record.tmux(env, "split-window", "-h", "-t", "project:notes", "-c", "/work", "bash -lc 'printf \"api console\\nGET /health 200\\n\"; exec bash -i'")
    record.tmux(env, "new-window", "-d", "-t", "project", "-n", "worker", "-c", "/work", "bash -lc 'printf \"worker build\\nstep 12 complete\\n\"; exec bash -i'")
    record.tmux(env, "new-session", "-d", "-s", "ops", "-n", "deploy", "-c", "/work", "bash -lc 'printf \"deploy checklist\\n[ok] tests\\n[pending] release\\n\"; exec bash -i'")
    record.tmux(env, "set-option", "-g", "pane-border-style", "fg=colour245")
    record.tmux(env, "set-option", "-g", "pane-active-border-style", "fg=colour34")
    record.tmux(env, "select-window", "-t", "project:notes")


def search(term: record.ScreenRecording, value: str) -> None:
    term.key("slash", pause=0.15)
    term.text(value, pause=0.025)
    term.key("Return", pause=0.45)


def leave_tmux(term: record.ScreenRecording) -> None:
    term.key("ctrl+q", pause=0.15)
    record.tmux(term.env, "detach-client", check=False)
    term.hold(0.45)


def walk(term: record.ScreenRecording) -> None:
    h = term.hold
    h(1.2)

    # Export the current tmux layout and captured pane text from inside tmuxtui.
    term.command(f"export {EXPORT}")
    h(1.2)
    term.key("q", pause=0.5)
    h(0.8)

    # Simulate losing the tmux server, then reopen tmuxtui with the export file.
    record.tmux(term.env, "kill-server", check=False)
    h(0.8)
    term.text(f"{term.binary} {EXPORT}", pause=0.01)
    term.key("Return", pause=1.0)
    h(1.2)

    # Open restored panes so the inert captured text is visible after import.
    search(term, "notes")
    term.key("Return", pause=0.5)
    h(1.4)
    leave_tmux(term)
    search(term, "worker")
    term.key("Return", pause=0.5)
    h(1.4)
    leave_tmux(term)
    h(1.0)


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
    sessions = record.tmux(env, "list-sessions", "-F", "#{session_name}").stdout.splitlines()
    windows = record.tmux(env, "list-windows", "-a", "-F", "#{session_name}:#{window_name}:#{window_panes}").stdout.splitlines()
    panes = record.tmux(env, "list-panes", "-a", "-F", "#{pane_id}").stdout.splitlines()
    captures = [record.tmux(env, "capture-pane", "-J", "-p", "-t", pane).stdout for pane in panes]
    restored = "\n".join(captures)
    ok = (
        EXPORT.exists()
        and len(samples) >= 8
        and moving >= 2
        and sessions == ["ops", "project"]
        and "project:notes:2" in windows
        and "project:worker:1" in windows
        and "ops:deploy:1" in windows
        and "restored from tmuxtui export" in restored
        and "job notes" in restored
        and "worker build" in restored
    )
    VERIFY.write_text("\n".join([f"video={VIDEO}", f"gif={GIF}", f"export={EXPORT}", f"ffprobe={json.dumps(json.loads(ffprobe.stdout), sort_keys=True)}", f"samples={len(samples)}", f"min_contrast={min(item['contrast'] for item in stats):.2f}", f"min_colors={min(item['colors'] for item in stats)}", f"moving_pairs={moving}/{len(diffs)}", f"sessions={sessions}", f"windows={windows}", f"restored_text={ok}", ""]))
    if not ok:
        raise RuntimeError("export restore demo verification failed")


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
    print(EXPORT)
    print(VERIFY)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"export restore demo recording failed: {error}", file=sys.stderr)
        raise
