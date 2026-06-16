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
    graph = "python3 - <<'PY'\nimport math, os, time\nwidth = 48\nfor tick in range(240):\n    os.system('clear')\n    print('utilization')\n    print('cpu  mem  io')\n    for row in range(16):\n        value = int((math.sin((tick + row) / 3) + 1) * width / 2)\n        print(f'{row:02} ' + '#' * value)\n    time.sleep(.12)\nPY"
    record.tmux(env, "new-session", "-d", "-s", "project", "-n", "dashboard", "-c", "/work", graph)
    tree_pane = record.tmux(env, "split-window", "-h", "-P", "-F", "#{pane_id}", "-t", "project:dashboard", "-c", "/work", "bash -lc 'printf \"workspace\\n|-- src\\n|-- demo\\n|-- README.md\\n+-- export.txt\\n\"; exec bash -i'").stdout.strip()
    record.tmux(env, "split-window", "-v", "-t", tree_pane, "-c", "/work", "vi README.md")
    for session in ["ops", "docs"]:
        record.tmux(env, "new-session", "-d", "-s", session, "-n", "one", "-c", "/work", "bash -lc 'printf \"empty workspace\\n\"; exec bash -i'")
        record.tmux(env, "new-window", "-d", "-t", session, "-n", "two", "-c", "/work", "bash -lc 'printf \"empty workspace\\n\"; exec bash -i'")
    record.tmux(env, "new-window", "-d", "-t", "project", "-n", "scratch", "-c", "/work", "bash -lc 'printf \"scratch window\\n\"; exec bash -i'")
    record.tmux(env, "set-option", "-g", "pane-border-style", "fg=colour245")
    record.tmux(env, "set-option", "-g", "pane-active-border-style", "fg=colour34")
    record.tmux(env, "select-window", "-t", "project:dashboard")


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

    # Enter the live tmux layout before exporting so the restore has a clear before/after.
    search(term, "dashboard")
    term.key("Return", pause=0.5)
    h(2.0)
    leave_tmux(term)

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

    # Reopen the same restored window.
    search(term, "dashboard")
    term.key("Return", pause=0.5)
    h(2.2)
    leave_tmux(term)
    h(0.8)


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
    captures = [record.tmux(env, "capture-pane", "-J", "-p", "-t", pane, "-S", "-").stdout for pane in panes]
    restored = "\n".join(captures)
    checks = {
        "has_restore_banner": "restored from tmuxtui export" in restored,
        "has_utilization": "utilization" in restored,
        "has_workspace": "workspace" in restored,
        "has_vi_command": "original command: vi" in restored,
    }
    ok = (
        EXPORT.exists()
        and len(samples) >= 8
        and moving >= 2
        and sessions == ["docs", "ops", "project"]
        and "project:dashboard:3" in windows
        and "project:scratch:1" in windows
        and "ops:one:1" in windows
        and "ops:two:1" in windows
        and "docs:one:1" in windows
        and "docs:two:1" in windows
        and "restored from tmuxtui export" in restored
        and "utilization" in restored
        and "workspace" in restored
        and "original command: vi" in restored
    )
    VERIFY.write_text("\n".join([f"video={VIDEO}", f"gif={GIF}", f"export={EXPORT}", f"ffprobe={json.dumps(json.loads(ffprobe.stdout), sort_keys=True)}", f"samples={len(samples)}", f"min_contrast={min(item['contrast'] for item in stats):.2f}", f"min_colors={min(item['colors'] for item in stats)}", f"moving_pairs={moving}/{len(diffs)}", f"sessions={sessions}", f"windows={windows}", f"checks={checks}", f"restored_text={ok}", ""]))
    if not ok:
        raise RuntimeError("export restore demo verification failed")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    record.VIDEO = VIDEO
    env = record.setup_env()
    env["TMUXTUI_DEMO_FONT_SIZE"] = "13"
    env["TMUXTUI_DEMO_GEOMETRY"] = "150x43+0+0"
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
