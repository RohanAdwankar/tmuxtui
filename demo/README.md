# tmuxtui demo

`demo/run.sh` builds a Docker image, runs `tmuxtui` only inside that container, records a feature walkthrough, and writes:

- `demo/out/tmuxtui-demo.mp4`
- `demo/tmuxtui-demo.gif`

`demo/run-alerts.sh` records the tmux activity alert demo and writes:

- `demo/out/alert-demo.mp4`
- `demo/alert-demo.gif`
- `demo/out/alert-demo-verification.txt`

`demo/run-preview-scroll.sh` records the preview scroll demo and writes:

- `demo/out/preview-scroll-demo.mp4`
- `demo/preview-scroll-demo.gif`
- `demo/out/preview-scroll-verification.txt`

`demo/run-export-restore.sh` records the export and restore demo and writes:

- `demo/out/export-restore-demo.mp4`
- `demo/export-restore-demo.gif`
- `demo/out/export.txt`
- `demo/out/export-restore-verification.txt`

`demo/run-move-scroll.sh` records the move-mode and sidebar-scroll demo and writes:

- `demo/out/move-scroll-demo.mp4`
- `demo/move-scroll-demo.gif`
- `demo/out/move-scroll-demo-verification.txt`

The recorder builds an isolated tmux server, opens `tmuxtui` in xterm under Xvfb, drives the window with xdotool, records the X display with ffmpeg, then checks extracted frames for contrast and motion.
