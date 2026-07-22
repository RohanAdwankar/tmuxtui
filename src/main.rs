mod app;
mod managed_config;
mod tmux;
mod ui;

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::Result;
use crossterm::{
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::{app::App, managed_config::ManagedConfig, tmux::Tmux};

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--config") {
        let managed = ManagedConfig::bootstrap()?;
        let tmux = Tmux::new(managed);
        tmux.ensure_ready()?;
        return Ok(());
    }

    if let Some(path) = args.first() {
        let managed = ManagedConfig::bootstrap()?;
        let tmux = Tmux::new(managed);
        tmux.ensure_ready()?;
        let path = PathBuf::from(path);
        let conflicts = tmux.import_conflicts(&path)?;
        if !conflicts.is_empty() {
            print!(
                "existing sessions will be overwritten: {}. continue? [y/N] ",
                conflicts.join(", ")
            );
            io::stdout().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            if !confirmed(&answer) {
                return Ok(());
            }
            for session in conflicts {
                tmux.kill_session(&session)?;
            }
        }
        tmux.import_layout(&path)?;
    } else {
        let managed = ManagedConfig::bootstrap()?;
        let tmux = Tmux::new(managed);
        tmux.ensure_ready()?;
        let autosave_path = tmux.autosave_path();
        if tmux.autosave() && autosave_path.exists() && !tmux.has_sessions()? {
            tmux.import_layout(&autosave_path)?;
        }
    }

    loop {
        let managed = ManagedConfig::bootstrap()?;
        let tmux = Tmux::new(managed);
        tmux.ensure_ready()?;

        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;

        let result = run_app(&mut terminal, App::new(tmux.clone()));

        disable_raw_mode()?;
        execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
        terminal.show_cursor()?;

        match result? {
            Some(target) => {
                tmux.attach(&target)?;
                clear_tmux_detach_line()?;
            }
            None => {
                if tmux.autosave() && tmux.has_sessions()? {
                    tmux.export_layout(tmux.autosave_path())?;
                }
                return Ok(());
            }
        }
    }
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    mut app: App,
) -> Result<Option<crate::tmux::TargetKind>> {
    app.run(terminal)
}

fn clear_tmux_detach_line() -> Result<()> {
    print!("\x1b[1A\x1b[2K\r");
    io::stdout().flush()?;
    Ok(())
}

fn confirmed(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    #[test]
    fn accepts_only_explicit_overwrite_confirmation() {
        assert!(super::confirmed(" y "));
        assert!(super::confirmed("YES"));
        assert!(!super::confirmed(""));
        assert!(!super::confirmed("no"));
    }
}
