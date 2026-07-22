use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    path::Path,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};

use crate::managed_config::{KeyBindings, ManagedConfig};

const SNAPSHOT_SEP: char = '|';

#[derive(Clone, Debug)]
pub struct Tmux {
    managed: ManagedConfig,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub attached: bool,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug)]
pub struct Window {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub activity: bool,
    pub bell: bool,
    pub session_id: String,
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub id: String,
    pub current_command: String,
    pub current_path: String,
    pub active: bool,
    pub zoomed: bool,
    pub window_id: String,
}

#[derive(Clone, Debug)]
pub enum TargetKind {
    Session(String),
    Window {
        session_id: String,
        window_id: String,
    },
    Pane {
        session_id: String,
        window_id: String,
        pane_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastTarget {
    pub session_id: String,
    pub window_id: Option<String>,
    pub pane_id: Option<String>,
}

impl Tmux {
    pub fn new(managed: ManagedConfig) -> Self {
        Self { managed }
    }

    pub fn ensure_ready(&self) -> Result<()> {
        self.run_with_config(["start-server"])?;
        self.reload_config()?;
        self.clear_stale_pane_options()?;
        Ok(())
    }

    pub fn show_hints(&self) -> bool {
        self.managed.settings().show_hints
    }

    pub fn sidebar_percent(&self) -> u8 {
        self.managed.settings().sidebar_percent
    }

    pub fn sidebar_auto(&self) -> bool {
        self.managed.settings().sidebar_auto
    }

    pub fn autosave(&self) -> bool {
        self.managed.settings().autosave
    }

    pub fn autosave_path(&self) -> PathBuf {
        self.managed.autosave_path()
    }

    pub fn watch_idle_seconds(&self) -> u64 {
        self.managed.settings().watch_idle_seconds
    }

    pub fn key_bindings(&self) -> &KeyBindings {
        &self.managed.settings().key_bindings
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        let sessions_raw = self.run_or_empty([
            "list-sessions",
            "-F",
            "#{session_id}|#{session_name}|#{session_attached}",
        ])?;

        let windows_raw = self.run_or_empty([
            "list-windows",
            "-a",
            "-F",
            "#{session_id}|#{window_id}|#{window_name}|#{window_active}|#{window_activity_flag}|#{window_bell_flag}",
        ])?;

        let panes_raw = self.run_or_empty([
            "list-panes",
            "-a",
            "-F",
            "#{window_id}|#{pane_id}|#{pane_title}|#{pane_current_command}|#{pane_current_path}|#{pane_active}|#{window_zoomed_flag}",
        ])?;

        let mut sessions = parse_sessions(&sessions_raw);
        let mut windows = parse_windows(&windows_raw);
        let panes = parse_panes(&panes_raw);

        for pane in panes {
            if let Some(window) = windows
                .iter_mut()
                .find(|window| window.id == pane.window_id)
            {
                window.panes.push(pane);
            }
        }

        for window in windows {
            if let Some(session) = sessions
                .iter_mut()
                .find(|session| session.id == window.session_id)
            {
                session.windows.push(window);
            }
        }

        sessions.sort_by(|left, right| left.name.cmp(&right.name));

        Ok(Snapshot { sessions })
    }

    pub fn capture_pane(&self, pane_id: &str) -> Result<String> {
        self.run(capture_pane_args(pane_id))
    }

    pub fn archive_panes(&self, name: &str, panes: &[(String, String)]) -> Result<String> {
        let archive_dir = self.managed.archive_dir();
        fs::create_dir_all(&archive_dir).with_context(|| {
            format!(
                "failed to create archive directory at {}",
                archive_dir.display()
            )
        })?;

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("system time before unix epoch")?
            .as_secs();
        let path = archive_dir.join(format!("{timestamp}-{}.txt", archive_name(name)));
        let mut output = String::new();
        output.push_str(&format!("archive: {name}\n"));
        output.push_str(&format!("created: {timestamp}\n"));

        for (label, pane_id) in panes {
            output.push_str(&format!("\n--- {label} {pane_id} ---\n"));
            output.push_str(&self.capture_full_pane(pane_id)?);
            output.push('\n');
        }

        fs::write(&path, output)
            .with_context(|| format!("failed to write archive at {}", path.display()))?;
        Ok(path.display().to_string())
    }

    pub fn create_session(&self, name: &str) -> Result<String> {
        let output = if name.is_empty() {
            self.run(["new-session", "-P", "-F", "#{session_id}", "-d"])
        } else {
            self.run(["new-session", "-P", "-F", "#{session_id}", "-d", "-s", name])
        }?;
        Ok(output.trim().to_owned())
    }

    fn capture_full_pane(&self, pane_id: &str) -> Result<String> {
        self.run(["capture-pane", "-J", "-p", "-t", pane_id, "-S", "-"])
    }

    pub fn export_layout(&self, path: impl AsRef<Path>) -> Result<String> {
        let path = path.as_ref();
        let snapshot = self.snapshot()?;
        let layouts = self.window_layouts()?;
        let mut export = ExportFile {
            sessions: Vec::new(),
        };

        for session in snapshot.sessions {
            let mut exported_session = ExportSession {
                name: session.name,
                attached: session.attached,
                windows: Vec::new(),
            };
            for window in session.windows {
                let mut exported_window = ExportWindow {
                    name: window.name,
                    active: window.active,
                    layout: layouts.get(&window.id).cloned().unwrap_or_default(),
                    panes: Vec::new(),
                };
                for pane in window.panes {
                    exported_window.panes.push(ExportPane {
                        path: pane.current_path,
                        command: pane.current_command,
                        active: pane.active,
                        text: self.capture_full_pane(&pane.id)?,
                    });
                }
                exported_session.windows.push(exported_window);
            }
            export.sessions.push(exported_session);
        }

        fs::write(path, export.render())
            .with_context(|| format!("failed to write export at {}", path.display()))?;
        Ok(path.display().to_string())
    }

    pub fn has_sessions(&self) -> Result<bool> {
        Ok(!self
            .run_or_empty(["list-sessions", "-F", "#{session_name}"])?
            .trim()
            .is_empty())
    }

    pub fn import_conflicts(&self, path: impl AsRef<Path>) -> Result<Vec<String>> {
        let raw = fs::read_to_string(path.as_ref())?;
        let export = ExportFile::parse(&raw)?;
        Ok(conflicting_session_names(
            &export,
            &self.snapshot()?.sessions,
        ))
    }

    pub fn import_layout(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read export at {}", path.display()))?;
        let export = ExportFile::parse(&raw)?;
        let mut active_session = None;
        let restore_dir = std::env::temp_dir().join(format!(
            "tmuxtui-restore-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .context("system time before unix epoch")?
                .as_nanos()
        ));
        fs::create_dir_all(&restore_dir)
            .with_context(|| format!("failed to create {}", restore_dir.display()))?;

        for (session_index, session) in export.sessions.iter().enumerate() {
            let Some(first_window) = session.windows.first() else {
                continue;
            };
            let first_pane = first_window.panes.first();
            let first_path = pane_path(first_pane);
            let first_restore = restore_file(&restore_dir, session_index, 0, 0, first_pane)?;
            let output = self.run([
                "new-session",
                "-d",
                "-P",
                "-F",
                "#{session_id}|#{window_id}|#{pane_id}",
                "-s",
                &session.name,
                "-n",
                &first_window.name,
                "-c",
                first_path,
                &restore_command(&first_restore),
            ])?;
            let (session_id, first_window_id, first_pane_id) = parse_created_ids(&output)?;
            let mut active_window = None;
            let mut active_pane = if first_pane.is_some_and(|pane| pane.active) {
                Some(first_pane_id.clone())
            } else {
                None
            };

            self.prepare_window_layout(&first_window_id, &first_window.layout)?;
            self.restore_extra_panes(
                &restore_dir,
                session_index,
                0,
                &first_window_id,
                &first_pane_id,
                &first_window.panes[1..],
                &mut active_pane,
            )?;
            self.apply_window_layout(&first_window_id, &first_window.layout)?;
            if first_window.active {
                active_window = Some(first_window_id.clone());
            }
            if let Some(pane_id) = active_pane.as_deref() {
                self.run(["select-pane", "-t", pane_id])?;
            }

            for (window_index, window) in session.windows.iter().enumerate().skip(1) {
                let first_pane = window.panes.first();
                let first_path = pane_path(first_pane);
                let first_restore =
                    restore_file(&restore_dir, session_index, window_index, 0, first_pane)?;
                let output = self.run([
                    "new-window",
                    "-d",
                    "-P",
                    "-F",
                    "#{window_id}|#{pane_id}",
                    "-t",
                    &session_id,
                    "-n",
                    &window.name,
                    "-c",
                    first_path,
                    &restore_command(&first_restore),
                ])?;
                let (window_id, pane_id) = parse_created_window(&output)?;
                let mut window_active_pane = if first_pane.is_some_and(|pane| pane.active) {
                    Some(pane_id.clone())
                } else {
                    None
                };
                self.prepare_window_layout(&window_id, &window.layout)?;
                self.restore_extra_panes(
                    &restore_dir,
                    session_index,
                    window_index,
                    &window_id,
                    &pane_id,
                    &window.panes[1..],
                    &mut window_active_pane,
                )?;
                self.apply_window_layout(&window_id, &window.layout)?;
                if let Some(pane_id) = window_active_pane.as_deref() {
                    self.run(["select-pane", "-t", pane_id])?;
                }
                if window.active {
                    active_window = Some(window_id);
                }
            }

            if let Some(window_id) = active_window.as_deref() {
                self.run(["select-window", "-t", window_id])?;
            }
            if session.attached || active_session.is_none() {
                active_session = Some(session_id);
            }
        }

        if let Some(session_id) = active_session.as_deref() {
            self.run(["switch-client", "-t", session_id])
                .or_else(|error| {
                    if error.to_string().contains("no current client") {
                        Ok(String::new())
                    } else {
                        Err(error)
                    }
                })?;
        }
        Ok(())
    }

    fn restore_extra_panes(
        &self,
        restore_dir: &Path,
        session_index: usize,
        window_index: usize,
        window_id: &str,
        base_pane_id: &str,
        panes: &[ExportPane],
        active_pane: &mut Option<String>,
    ) -> Result<()> {
        let mut target_pane_id = base_pane_id.to_owned();
        for (offset, pane) in panes.iter().enumerate() {
            let pane_index = offset + 1;
            let restore = restore_file(
                restore_dir,
                session_index,
                window_index,
                pane_index,
                Some(pane),
            )?;
            let output = self.run([
                "split-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                &target_pane_id,
                "-c",
                &pane.path,
                &restore_command(&restore),
            ])?;
            let pane_id = output.trim().to_owned();
            if pane.active {
                *active_pane = Some(pane_id.clone());
            }
            target_pane_id = pane_id;
            self.run(["select-layout", "-t", window_id, "tiled"])?;
        }
        Ok(())
    }

    fn prepare_window_layout(&self, window_id: &str, layout: &str) -> Result<()> {
        if let Some((width, height)) = layout_size(layout) {
            let width = width.to_string();
            let height = height.to_string();
            self.run([
                "resize-window",
                "-t",
                window_id,
                "-x",
                &width,
                "-y",
                &height,
            ])?;
        }
        Ok(())
    }

    fn apply_window_layout(&self, window_id: &str, layout: &str) -> Result<()> {
        if !layout.is_empty() {
            self.run(["select-layout", "-t", window_id, layout])?;
        }
        self.run([
            "set-window-option",
            "-t",
            window_id,
            "window-size",
            "latest",
        ])?;
        Ok(())
    }

    fn window_layouts(&self) -> Result<HashMap<String, String>> {
        Ok(self
            .run_or_empty(["list-windows", "-a", "-F", "#{window_id}\t#{window_layout}"])?
            .lines()
            .filter_map(|line| {
                let (window_id, layout) = line.split_once('\t')?;
                Some((window_id.to_owned(), layout.to_owned()))
            })
            .collect())
    }

    pub fn rename_session(&self, session_id: &str, name: &str) -> Result<()> {
        self.run(["rename-session", "-t", session_id, name])
            .map(|_| ())
    }

    pub fn kill_session(&self, session_id: &str) -> Result<()> {
        self.run(["kill-session", "-t", session_id]).map(|_| ())
    }

    pub fn new_window(
        &self,
        session_id: &str,
        base_pane_id: Option<&str>,
        name: &str,
    ) -> Result<String> {
        let mut args = vec![
            "new-window",
            "-P",
            "-F",
            "#{window_id}",
            "-d",
            "-t",
            session_id,
        ];

        let start_path = match base_pane_id {
            Some(pane_id) => Some(self.pane_current_path(pane_id)?),
            None => Some(self.session_current_path(session_id)?),
        };
        if let Some(path) = start_path.as_deref() {
            args.push("-c");
            args.push(path);
        }
        if !name.is_empty() {
            args.push("-n");
            args.push(name);
        }

        let output = self.run(args)?;
        Ok(output.trim().to_owned())
    }

    pub fn rename_window(&self, window_id: &str, name: &str) -> Result<()> {
        self.run(["rename-window", "-t", window_id, name])
            .map(|_| ())
    }

    pub fn kill_window(&self, window_id: &str) -> Result<()> {
        self.run(["kill-window", "-t", window_id]).map(|_| ())
    }

    pub fn move_window_to_session(&self, window_id: &str, session_id: &str) -> Result<()> {
        let target = format!("{session_id}:");
        self.run(["move-window", "-s", window_id, "-t", &target])
            .map(|_| ())
    }

    pub fn swap_windows(&self, window_id: &str, target_window_id: &str) -> Result<()> {
        self.run(["swap-window", "-s", window_id, "-t", target_window_id])
            .map(|_| ())
    }

    pub fn move_window_to_new_session(&self, window_id: &str) -> Result<String> {
        let (session_id, dummy_window_id) = self.create_session_with_window("")?;
        self.move_window_to_session(window_id, &session_id)?;
        self.kill_window(&dummy_window_id)?;
        Ok(session_id)
    }

    pub fn split_pane(&self, pane_id: &str, vertical: bool) -> Result<String> {
        let output = self.run([
            "split-window",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            pane_id,
            "-c",
            "#{pane_current_path}",
            if vertical { "-h" } else { "-v" },
        ])?;
        Ok(output.trim().to_owned())
    }

    fn pane_current_path(&self, pane_id: &str) -> Result<String> {
        self.run([
            "display-message",
            "-p",
            "-t",
            pane_id,
            "#{pane_current_path}",
        ])
        .map(|output| output.trim().to_owned())
    }

    fn session_current_path(&self, session_id: &str) -> Result<String> {
        self.run([
            "display-message",
            "-p",
            "-t",
            session_id,
            "#{pane_current_path}",
        ])
        .map(|output| output.trim().to_owned())
    }

    fn create_session_with_window(&self, name: &str) -> Result<(String, String)> {
        let output = if name.is_empty() {
            self.run([
                "new-session",
                "-P",
                "-F",
                "#{session_id}\t#{window_id}",
                "-d",
            ])
        } else {
            self.run([
                "new-session",
                "-P",
                "-F",
                "#{session_id}\t#{window_id}",
                "-d",
                "-s",
                name,
            ])
        }?;
        let mut parts = output.trim().split('\t');
        let session_id = parts
            .next()
            .context("missing created session id")?
            .to_owned();
        let window_id = parts
            .next()
            .context("missing created window id")?
            .to_owned();
        Ok((session_id, window_id))
    }

    pub fn rename_pane(&self, pane_id: &str, name: &str) -> Result<()> {
        self.run(["select-pane", "-t", pane_id, "-T", name])
            .map(|_| ())
    }

    pub fn kill_pane(&self, pane_id: &str) -> Result<()> {
        self.run(["kill-pane", "-t", pane_id]).map(|_| ())
    }

    pub fn move_pane_to_window(&self, pane_id: &str, target_pane_id: &str) -> Result<()> {
        self.run(["join-pane", "-h", "-f", "-s", pane_id, "-t", target_pane_id])
            .map(|_| ())
    }

    pub fn swap_panes(&self, pane_id: &str, target_pane_id: &str) -> Result<()> {
        self.run(["swap-pane", "-s", pane_id, "-t", target_pane_id])
            .map(|_| ())
    }

    pub fn move_pane_to_new_window(&self, pane_id: &str, session_id: &str) -> Result<String> {
        let target = format!("{session_id}:");
        let output = self.run([
            "break-pane",
            "-d",
            "-P",
            "-F",
            "#{window_id}",
            "-s",
            pane_id,
            "-t",
            &target,
        ])?;
        Ok(output.trim().to_owned())
    }

    pub fn move_pane_to_new_session(&self, pane_id: &str) -> Result<String> {
        let (session_id, dummy_window_id) = self.create_session_with_window("")?;
        self.move_pane_to_new_window(pane_id, &session_id)?;
        self.kill_window(&dummy_window_id)?;
        Ok(session_id)
    }

    pub fn toggle_zoom(&self, pane_id: &str) -> Result<()> {
        self.run(["resize-pane", "-t", pane_id, "-Z"]).map(|_| ())
    }

    pub fn attach_remote_tmux(&self, pane_id: &str) -> Result<()> {
        self.run([
            "send-keys",
            "-t",
            pane_id,
            "tmux new-session -A -s tmuxtui",
            "C-m",
        ])
        .map(|_| ())
    }

    pub fn attach(&self, target: &TargetKind) -> Result<()> {
        self.apply_pinned_pane(target)?;
        match target {
            TargetKind::Session(session_id) => {
                self.exec_attach(["attach-session", "-t", session_id])
            }
            TargetKind::Window {
                session_id,
                window_id,
            } => {
                self.run(["select-window", "-t", window_id])?;
                self.exec_attach(["attach-session", "-t", session_id])
            }
            TargetKind::Pane {
                session_id,
                window_id,
                pane_id,
            } => {
                self.run(["select-window", "-t", window_id])?;
                self.run(["select-pane", "-t", pane_id])?;
                self.exec_attach(["attach-session", "-t", session_id])
            }
        }
    }

    pub fn has_tmux_binary(&self) -> Result<()> {
        let output = Command::new("tmux")
            .arg("-V")
            .output()
            .context("failed to execute tmux")?;
        if output.status.success() {
            Ok(())
        } else {
            bail!("tmux is installed but not usable")
        }
    }

    pub fn set_show_hints(&mut self, show_hints: bool) -> Result<()> {
        self.managed.set_show_hints(show_hints)?;
        self.reload_config()
    }

    pub fn set_show_status(&mut self, show_status: bool) -> Result<()> {
        self.managed.set_show_status(show_status)?;
        self.reload_config()
    }

    pub fn set_sidebar_percent(&mut self, sidebar_percent: u8) -> Result<()> {
        self.managed.set_sidebar_percent(sidebar_percent)?;
        Ok(())
    }

    pub fn set_sidebar_auto(&mut self) -> Result<()> {
        self.managed.set_sidebar_auto()?;
        Ok(())
    }

    pub fn set_last_target(&self, target: &TargetKind) -> Result<()> {
        let (session_id, window_id, pane_id) = match target {
            TargetKind::Session(session_id) => (session_id.as_str(), "", ""),
            TargetKind::Window {
                session_id,
                window_id,
            } => (session_id.as_str(), window_id.as_str(), ""),
            TargetKind::Pane {
                session_id,
                window_id,
                pane_id,
            } => (session_id.as_str(), window_id.as_str(), pane_id.as_str()),
        };

        self.run(["set-option", "-gq", "@tmuxtui-session", session_id])?;
        self.run(["set-option", "-gq", "@tmuxtui-window", window_id])?;
        self.run(["set-option", "-gq", "@tmuxtui-pane", pane_id])?;
        Ok(())
    }

    pub fn set_pinned_pane(&self, pane_id: Option<&str>) -> Result<()> {
        self.run([
            "set-option",
            "-gq",
            "@tmuxtui-pinned-pane",
            pane_id.unwrap_or(""),
        ])?;
        Ok(())
    }

    pub fn toggle_caffeinate(&self, target_id: &str) -> Result<bool> {
        let mut entries = self.caffeinate_entries();
        if let Some(index) = entries
            .iter()
            .position(|entry| entry.target_id == target_id)
        {
            let entry = entries.remove(index);
            stop_caffeinate(entry.pid);
            self.set_caffeinate_entries(&entries)?;
            return Ok(false);
        }

        let pid = start_caffeinate()?;
        entries.push(CaffeinateEntry {
            target_id: target_id.to_owned(),
            pid,
        });
        self.set_caffeinate_entries(&entries)?;
        Ok(true)
    }

    pub fn caffeinated_target_ids(&self) -> Result<Vec<String>> {
        self.clear_stale_caffeinates()?;
        Ok(self
            .caffeinate_entries()
            .into_iter()
            .map(|entry| entry.target_id)
            .collect())
    }

    pub fn toggle_watch(&self, pane_id: &str) -> Result<bool> {
        let mut entries = self.watch_entries();
        if let Some(index) = entries.iter().position(|entry| entry.target_id == pane_id) {
            let entry = entries.remove(index);
            stop_caffeinate(entry.pid);
            self.set_watch_entries(&entries)?;
            return Ok(false);
        }

        let pid = start_caffeinate()?;
        entries.push(CaffeinateEntry {
            target_id: pane_id.to_owned(),
            pid,
        });
        self.set_watch_entries(&entries)?;
        Ok(true)
    }

    pub fn stop_watch(&self, pane_id: &str) -> Result<()> {
        let mut entries = self.watch_entries();
        if let Some(index) = entries.iter().position(|entry| entry.target_id == pane_id) {
            let entry = entries.remove(index);
            stop_caffeinate(entry.pid);
            self.set_watch_entries(&entries)?;
        }
        Ok(())
    }

    pub fn watched_pane_ids(&self) -> Result<Vec<String>> {
        self.clear_stale_watches()?;
        Ok(self
            .watch_entries()
            .into_iter()
            .map(|entry| entry.target_id)
            .collect())
    }

    pub fn pinned_pane(&self) -> Option<String> {
        self.option_value("@tmuxtui-pinned-pane")
    }

    pub fn last_target(&self) -> Option<LastTarget> {
        let session_id = self.option_value("@tmuxtui-session")?;
        Some(LastTarget {
            window_id: self.option_value("@tmuxtui-window"),
            pane_id: self.option_value("@tmuxtui-pane"),
            session_id,
        })
    }

    fn exec_attach<const N: usize>(&self, args: [&str; N]) -> Result<()> {
        let status = Command::new("tmux")
            .args(args)
            .status()
            .context("failed to execute tmux attach")?;
        if status.success() || status.code() == Some(1) {
            Ok(())
        } else {
            Err(anyhow!("attach failed"))
        }
    }

    fn run<I, S>(&self, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_command("tmux", args)
    }

    fn option_value(&self, option: &str) -> Option<String> {
        self.run(["show-options", "-gqv", option])
            .ok()
            .map(|output| output.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    fn reload_config(&self) -> Result<()> {
        self.run_or_empty([
            "source-file",
            self.managed.tmux_conf.to_string_lossy().as_ref(),
        ])?;
        Ok(())
    }

    fn clear_stale_pane_options(&self) -> Result<()> {
        if self
            .pinned_pane()
            .as_deref()
            .is_some_and(|pane_id| self.window_id_for_pane(pane_id).is_err())
        {
            self.set_pinned_pane(None)?;
        }

        if self
            .option_value("@tmuxtui-pane")
            .as_deref()
            .is_some_and(|pane_id| self.window_id_for_pane(pane_id).is_err())
        {
            self.run(["set-option", "-gq", "@tmuxtui-pane", ""])?;
        }

        self.clear_stale_caffeinates()?;
        self.clear_stale_watches()?;
        Ok(())
    }

    fn clear_stale_caffeinates(&self) -> Result<()> {
        let mut kept = Vec::new();
        for entry in self.caffeinate_entries() {
            if self.target_exists(&entry.target_id) && caffeinate_running(entry.pid) {
                kept.push(entry);
            } else {
                stop_caffeinate(entry.pid);
            }
        }
        if let Err(error) = self.set_caffeinate_entries(&kept) {
            if is_no_server_error(&error) {
                return Ok(());
            }
            return Err(error);
        }
        Ok(())
    }

    fn clear_stale_watches(&self) -> Result<()> {
        let mut kept = Vec::new();
        for entry in self.watch_entries() {
            if self.target_exists(&entry.target_id) && caffeinate_running(entry.pid) {
                kept.push(entry);
            } else {
                stop_caffeinate(entry.pid);
            }
        }
        if let Err(error) = self.set_watch_entries(&kept) {
            if is_no_server_error(&error) {
                return Ok(());
            }
            return Err(error);
        }
        Ok(())
    }

    fn caffeinate_entries(&self) -> Vec<CaffeinateEntry> {
        self.option_value("@tmuxtui-caffeinate")
            .map(|value| parse_caffeinate_entries(&value))
            .unwrap_or_default()
    }

    fn set_caffeinate_entries(&self, entries: &[CaffeinateEntry]) -> Result<()> {
        self.run([
            "set-option",
            "-gq",
            "@tmuxtui-caffeinate",
            &render_caffeinate_entries(entries),
        ])?;
        Ok(())
    }

    fn watch_entries(&self) -> Vec<CaffeinateEntry> {
        self.option_value("@tmuxtui-watch")
            .map(|value| parse_caffeinate_entries(&value))
            .unwrap_or_default()
    }

    fn set_watch_entries(&self, entries: &[CaffeinateEntry]) -> Result<()> {
        self.run([
            "set-option",
            "-gq",
            "@tmuxtui-watch",
            &render_caffeinate_entries(entries),
        ])?;
        Ok(())
    }

    fn target_exists(&self, target_id: &str) -> bool {
        self.run(["display-message", "-p", "-t", target_id, "#{session_id}"])
            .is_ok()
    }

    fn apply_pinned_pane(&self, target: &TargetKind) -> Result<()> {
        let Some(pinned_pane_id) = self.pinned_pane() else {
            return Ok(());
        };

        let Some((target_window_id, target_pane_id)) = self.pin_destination(target)? else {
            return Ok(());
        };

        let pinned_window_id = match self.window_id_for_pane(&pinned_pane_id) {
            Ok(window_id) => window_id,
            Err(_) => {
                self.set_pinned_pane(None)?;
                return Ok(());
            }
        };

        if pinned_window_id == target_window_id {
            return Ok(());
        }

        self.move_pane_to_window(&pinned_pane_id, &target_pane_id)?;
        Ok(())
    }

    fn pin_destination(&self, target: &TargetKind) -> Result<Option<(String, String)>> {
        match target {
            TargetKind::Session(session_id) => {
                let target_pane_id = self.active_pane_for_target(session_id)?;
                let target_window_id = self.window_id_for_pane(&target_pane_id)?;
                Ok(Some((target_window_id, target_pane_id)))
            }
            TargetKind::Window { window_id, .. } => {
                let target_pane_id = self.active_pane_for_target(window_id)?;
                Ok(Some((window_id.clone(), target_pane_id)))
            }
            TargetKind::Pane {
                window_id, pane_id, ..
            } => Ok(Some((window_id.clone(), pane_id.clone()))),
        }
    }

    fn active_pane_for_target(&self, target: &str) -> Result<String> {
        self.run(["display-message", "-p", "-t", target, "#{pane_id}"])
            .map(|output| output.trim().to_owned())
    }

    fn window_id_for_pane(&self, pane_id: &str) -> Result<String> {
        self.run(["display-message", "-p", "-t", pane_id, "#{window_id}"])
            .map(|output| output.trim().to_owned())
    }

    fn run_or_empty<I, S>(&self, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        match self.run(args) {
            Ok(output) => Ok(output),
            Err(error) if is_no_server_error(&error) => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    fn run_with_config<const N: usize>(&self, args: [&str; N]) -> Result<String> {
        let mut command = Command::new("tmux");
        command.arg("-f").arg(&self.managed.tmux_conf).args(args);
        let output = command.output().with_context(|| {
            format!(
                "failed to execute tmux with {}",
                self.managed.tmux_conf.display()
            )
        })?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Err(anyhow!(stderr))
        }
    }
}

fn run_command<I, S>(program: &str, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("failed to execute {program}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(anyhow!(stderr))
    }
}

fn is_no_server_error(error: &anyhow::Error) -> bool {
    let message = error.to_string();
    message.contains("no server running") || message.contains("failed to connect to server")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CaffeinateEntry {
    target_id: String,
    pid: u32,
}

fn parse_caffeinate_entries(raw: &str) -> Vec<CaffeinateEntry> {
    raw.split(';')
        .filter_map(|entry| {
            let (target_id, pid) = entry.split_once(':')?;
            Some(CaffeinateEntry {
                target_id: target_id.to_owned(),
                pid: pid.parse().ok()?,
            })
        })
        .collect()
}

fn render_caffeinate_entries(entries: &[CaffeinateEntry]) -> String {
    entries
        .iter()
        .map(|entry| format!("{}:{}", entry.target_id, entry.pid))
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(target_os = "macos")]
fn start_caffeinate() -> Result<u32> {
    start_caffeinate_command(caffeinate_shell_command())
}

#[cfg(target_os = "linux")]
fn start_caffeinate() -> Result<u32> {
    start_caffeinate_command(caffeinate_shell_command())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn start_caffeinate() -> Result<u32> {
    bail!("caffeinate is only available on macOS and Linux")
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_caffeinate_command(command: &str) -> Result<u32> {
    let output = Command::new("sh")
        .args(["-c", command])
        .output()
        .context("failed to start caffeinate")?;
    if !output.status.success() {
        bail!("failed to start caffeinate");
    }
    let pid = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u32>()
        .context("failed to read caffeinate pid")?;
    thread::sleep(Duration::from_millis(100));
    if !caffeinate_running(pid) {
        bail!("failed to start caffeinate");
    }
    Ok(pid)
}

#[cfg(target_os = "macos")]
fn caffeinate_shell_command() -> &'static str {
    "nohup caffeinate -dimsu </dev/null >/dev/null 2>&1 & echo $!"
}

#[cfg(target_os = "linux")]
fn caffeinate_shell_command() -> &'static str {
    "nohup systemd-inhibit --what=sleep:idle:handle-lid-switch --mode=block --why=tmuxtui sleep infinity </dev/null >/dev/null 2>&1 & echo $!"
}

fn stop_caffeinate(pid: u32) {
    if caffeinate_running(pid) {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
}

fn caffeinate_running(pid: u32) -> bool {
    let pid = pid.to_string();
    let alive = Command::new("kill")
        .args(["-0", &pid])
        .status()
        .is_ok_and(|status| status.success());
    if !alive {
        return false;
    }

    Command::new("ps")
        .args(["-p", &pid, "-o", "comm="])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .lines()
                    .any(caffeinate_process_name)
        })
}

#[cfg(target_os = "macos")]
fn caffeinate_process_name(name: &str) -> bool {
    name.ends_with("caffeinate")
}

#[cfg(target_os = "linux")]
fn caffeinate_process_name(name: &str) -> bool {
    name.ends_with("systemd-inhibit") || name == "sleep"
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn caffeinate_process_name(_name: &str) -> bool {
    false
}

fn archive_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('-').chars().take(80).collect::<String>();
    if trimmed.is_empty() {
        String::from("archive")
    } else {
        trimmed
    }
}

fn capture_pane_args(pane_id: &str) -> [&str; 7] {
    ["capture-pane", "-J", "-p", "-t", pane_id, "-S", "-"]
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExportFile {
    sessions: Vec<ExportSession>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExportSession {
    name: String,
    attached: bool,
    windows: Vec<ExportWindow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExportWindow {
    name: String,
    active: bool,
    layout: String,
    panes: Vec<ExportPane>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExportPane {
    path: String,
    command: String,
    active: bool,
    text: String,
}

fn conflicting_session_names(export: &ExportFile, existing: &[Session]) -> Vec<String> {
    export
        .sessions
        .iter()
        .filter(|saved| existing.iter().any(|live| live.name == saved.name))
        .map(|session| session.name.clone())
        .collect()
}

impl ExportFile {
    fn render(&self) -> String {
        let mut out = String::from("tmuxtui export v1\n");
        out.push_str(&format!("sessions {}\n", self.sessions.len()));
        for session in &self.sessions {
            out.push_str("session\n");
            write_string(&mut out, &session.name);
            out.push_str(&format!("attached {}\n", usize::from(session.attached)));
            out.push_str(&format!("windows {}\n", session.windows.len()));
            for window in &session.windows {
                out.push_str("window\n");
                write_string(&mut out, &window.name);
                write_string(&mut out, &window.layout);
                out.push_str(&format!("active {}\n", usize::from(window.active)));
                out.push_str(&format!("panes {}\n", window.panes.len()));
                for pane in &window.panes {
                    out.push_str("pane\n");
                    write_string(&mut out, &pane.path);
                    write_string(&mut out, &pane.command);
                    out.push_str(&format!("active {}\n", usize::from(pane.active)));
                    write_string(&mut out, &pane.text);
                }
            }
        }
        out
    }

    fn parse(raw: &str) -> Result<Self> {
        let mut parser = ExportParser { raw, offset: 0 };
        parser.expect_line("tmuxtui export v1")?;
        let sessions = parser.count_line("sessions")?;
        let mut parsed_sessions = Vec::new();
        for _ in 0..sessions {
            parser.expect_line("session")?;
            let name = parser.string()?;
            let attached = parser.bool_line("attached")?;
            let windows = parser.count_line("windows")?;
            let mut parsed_windows = Vec::new();
            for _ in 0..windows {
                parser.expect_line("window")?;
                let name = parser.string()?;
                let layout = parser.string()?;
                let active = parser.bool_line("active")?;
                let panes = parser.count_line("panes")?;
                let mut parsed_panes = Vec::new();
                for _ in 0..panes {
                    parser.expect_line("pane")?;
                    parsed_panes.push(ExportPane {
                        path: parser.string()?,
                        command: parser.string()?,
                        active: parser.bool_line("active")?,
                        text: parser.string()?,
                    });
                }
                parsed_windows.push(ExportWindow {
                    name,
                    active,
                    layout,
                    panes: parsed_panes,
                });
            }
            parsed_sessions.push(ExportSession {
                name,
                attached,
                windows: parsed_windows,
            });
        }
        Ok(Self {
            sessions: parsed_sessions,
        })
    }
}

struct ExportParser<'a> {
    raw: &'a str,
    offset: usize,
}

impl<'a> ExportParser<'a> {
    fn expect_line(&mut self, expected: &str) -> Result<()> {
        let line = self.line()?;
        if line == expected {
            Ok(())
        } else {
            bail!("invalid export: expected {expected}, got {line}")
        }
    }

    fn count_line(&mut self, label: &str) -> Result<usize> {
        let line = self.line()?;
        let Some(value) = line.strip_prefix(&format!("{label} ")) else {
            bail!("invalid export: expected {label} count, got {line}");
        };
        value.parse().context("invalid export count")
    }

    fn bool_line(&mut self, label: &str) -> Result<bool> {
        let line = self.line()?;
        let Some(value) = line.strip_prefix(&format!("{label} ")) else {
            bail!("invalid export: expected {label} bool, got {line}");
        };
        match value {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => bail!("invalid export bool: {value}"),
        }
    }

    fn string(&mut self) -> Result<String> {
        let len = self
            .line()?
            .parse::<usize>()
            .context("invalid string length")?;
        let end = self.offset + len;
        if end > self.raw.len() {
            bail!("invalid export: truncated string");
        }
        let value = self.raw[self.offset..end].to_owned();
        self.offset = end;
        if self.raw.as_bytes().get(self.offset) != Some(&b'\n') {
            bail!("invalid export: missing string terminator");
        }
        self.offset += 1;
        Ok(value)
    }

    fn line(&mut self) -> Result<&'a str> {
        let Some(relative_end) = self.raw[self.offset..].find('\n') else {
            bail!("invalid export: missing line");
        };
        let end = self.offset + relative_end;
        let line = &self.raw[self.offset..end];
        self.offset = end + 1;
        Ok(line)
    }
}

fn write_string(out: &mut String, value: &str) {
    out.push_str(&format!("{}\n{}\n", value.len(), value));
}

fn layout_size(layout: &str) -> Option<(u32, u32)> {
    let (width, height) = layout.split(",").nth(1)?.split_once("x")?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn restore_file(
    dir: &Path,
    session_index: usize,
    window_index: usize,
    pane_index: usize,
    pane: Option<&ExportPane>,
) -> Result<String> {
    let path = dir.join(format!("{session_index}-{window_index}-{pane_index}.txt"));
    let text = pane
        .map(restore_text)
        .unwrap_or_else(|| String::from("restored from tmuxtui export\n---\nempty pane\n"));
    fs::write(&path, text).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(path.display().to_string())
}

fn restore_text(pane: &ExportPane) -> String {
    format!(
        "restored from tmuxtui export\noriginal command: {}\noriginal path: {}\nprocess was not resumed; this is a fresh shell\n--- captured pane text ---\n{}\n",
        pane.command, pane.path, pane.text
    )
}

fn restore_command(path: &str) -> String {
    format!(
        "sh -lc 'cat {}; exec \"${{SHELL:-sh}}\" -i'",
        shell_quote(path)
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn pane_path(pane: Option<&ExportPane>) -> &str {
    pane.map(|pane| pane.path.as_str())
        .filter(|path| !path.is_empty() && Path::new(path).is_dir())
        .unwrap_or("/")
}

fn parse_created_ids(output: &str) -> Result<(String, String, String)> {
    let mut parts = output.trim().split(SNAPSHOT_SEP);
    Ok((
        parts.next().context("missing session id")?.to_owned(),
        parts.next().context("missing window id")?.to_owned(),
        parts.next().context("missing pane id")?.to_owned(),
    ))
}

fn parse_created_window(output: &str) -> Result<(String, String)> {
    let mut parts = output.trim().split(SNAPSHOT_SEP);
    Ok((
        parts.next().context("missing window id")?.to_owned(),
        parts.next().context("missing pane id")?.to_owned(),
    ))
}

fn parse_sessions(raw: &str) -> Vec<Session> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.split(SNAPSHOT_SEP);
            Some(Session {
                id: parts.next()?.to_owned(),
                name: parts.next()?.to_owned(),
                attached: parts.next()? == "1",
                windows: Vec::new(),
            })
        })
        .collect()
}

fn parse_windows(raw: &str) -> Vec<Window> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.split(SNAPSHOT_SEP);
            Some(Window {
                session_id: parts.next()?.to_owned(),
                id: parts.next()?.to_owned(),
                name: parts.next()?.to_owned(),
                active: parts.next()? == "1",
                activity: parts.next() == Some("1"),
                bell: parts.next() == Some("1"),
                panes: Vec::new(),
            })
        })
        .collect()
}

fn parse_panes(raw: &str) -> Vec<Pane> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.split(SNAPSHOT_SEP);
            let window_id = parts.next()?.to_owned();
            let id = parts.next()?.to_owned();
            parts.next()?;
            let current_command = parts.next()?.to_owned();
            let current_path = parts.next()?.to_owned();
            let active = parts.next()? == "1";
            Some(Pane {
                window_id,
                id,
                current_command,
                current_path,
                active,
                zoomed: active && parts.next()? == "1",
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        CaffeinateEntry, ExportFile, ExportPane, ExportSession, ExportWindow, Session, Snapshot,
        capture_pane_args, conflicting_session_names, layout_size, parse_caffeinate_entries,
        parse_panes, parse_sessions, parse_windows, render_caffeinate_entries, restore_text,
    };

    #[test]
    fn preview_capture_uses_scrollback_tail() {
        assert_eq!(
            capture_pane_args("%1"),
            ["capture-pane", "-J", "-p", "-t", "%1", "-S", "-"]
        );
    }

    #[test]
    fn parses_tmux_snapshot_rows() {
        let sessions = parse_sessions("$1|dev|1\n");
        let windows = parse_windows("$1|@1|editor|1|0|1\n");
        let panes = parse_panes("@1|%1|main|nvim|/Users/me/project|1|0\n");

        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "dev");
        assert!(sessions[0].attached);

        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].session_id, "$1");
        assert_eq!(windows[0].name, "editor");
        assert!(windows[0].active);
        assert!(!windows[0].activity);
        assert!(windows[0].bell);

        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].window_id, "@1");
        assert_eq!(panes[0].current_command, "nvim");
        assert_eq!(panes[0].current_path, "/Users/me/project");
        assert!(panes[0].active);
        assert!(!panes[0].zoomed);
    }

    #[test]
    fn zoomed_window_marks_only_active_pane() {
        let panes = parse_panes("@1|%1|main|zsh|/tmp|0|1\n@1|%2|main|zsh|/tmp|1|1\n");

        assert!(!panes[0].zoomed);
        assert!(panes[1].zoomed);
    }

    #[test]
    fn keeps_tmux_pane_listing_order() {
        let panes = parse_panes("@1|%10|main|zsh|/tmp|1|0\n@1|%2|main|zsh|/tmp|0|0\n");

        assert_eq!(panes[0].id, "%10");
        assert_eq!(panes[1].id, "%2");
    }

    #[test]
    fn finds_only_saved_sessions_that_already_exist() {
        let export = ExportFile {
            sessions: vec![
                ExportSession {
                    name: String::from("workspace"),
                    attached: false,
                    windows: vec![],
                },
                ExportSession {
                    name: String::from("archive"),
                    attached: false,
                    windows: vec![],
                },
            ],
        };
        let snapshot = Snapshot {
            sessions: vec![Session {
                id: String::from("session-id"),
                name: String::from("archive"),
                attached: false,
                windows: vec![],
            }],
        };

        assert_eq!(
            conflicting_session_names(&export, &snapshot.sessions),
            vec![String::from("archive")]
        );
    }

    #[test]
    fn export_round_trip_preserves_multiline_text() {
        let export = ExportFile {
            sessions: vec![ExportSession {
                name: String::from("dev"),
                attached: true,
                windows: vec![ExportWindow {
                    name: String::from("editor"),
                    active: true,
                    layout: String::from("layout text"),
                    panes: vec![ExportPane {
                        path: String::from("/work"),
                        command: String::from("nvim"),
                        active: true,
                        text: String::from("one\ntwo\nthree"),
                    }],
                }],
            }],
        };

        assert_eq!(
            ExportFile::parse(&export.render()).expect("parse export"),
            export
        );
    }

    #[test]
    fn reads_window_size_from_tmux_layout() {
        assert_eq!(
            layout_size("6d1a,283x46,0,0{119x46,0,0,1,163x46,120,0,2}"),
            Some((283, 46))
        );
        assert_eq!(layout_size(""), None);
    }

    #[test]
    fn restore_text_marks_process_as_inert() {
        let text = restore_text(&ExportPane {
            path: String::from("/work"),
            command: String::from("codex"),
            active: false,
            text: String::from("last frame"),
        });

        assert!(text.contains("original command: codex"));
        assert!(text.contains("process was not resumed"));
        assert!(text.contains("last frame"));
    }

    #[test]
    fn keeps_tmux_window_listing_order() {
        let windows = parse_windows("$1|@10|zsh|1|0|0\n$1|@2|agent|0|1|0\n");

        assert_eq!(windows[0].id, "@10");
        assert_eq!(windows[0].name, "zsh");
        assert_eq!(windows[1].id, "@2");
        assert_eq!(windows[1].name, "agent");
        assert!(windows[1].activity);
    }

    #[test]
    fn round_trips_caffeinate_entries() {
        let entries = vec![
            CaffeinateEntry {
                target_id: String::from("$1"),
                pid: 12,
            },
            CaffeinateEntry {
                target_id: String::from("@2"),
                pid: 34,
            },
            CaffeinateEntry {
                target_id: String::from("%3"),
                pid: 56,
            },
        ];

        let rendered = render_caffeinate_entries(&entries);

        assert_eq!(rendered, "$1:12;@2:34;%3:56");
        assert_eq!(parse_caffeinate_entries(&rendered), entries);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_caffeinate_accepts_systemd_inhibit_process() {
        assert!(super::caffeinate_shell_command().contains("systemd-inhibit"));
        assert!(super::caffeinate_shell_command().contains("handle-lid-switch"));
        assert!(super::caffeinate_process_name("systemd-inhibit"));
        assert!(super::caffeinate_process_name("sleep"));
        assert!(!super::caffeinate_process_name("bash"));
    }
}
