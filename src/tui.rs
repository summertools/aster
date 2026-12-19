//! Terminal lifecycle and the interactive event loop.
//!
//! The terminal is restored on normal exit, on errors, on termination signals,
//! and on panics in the main thread. Worker-thread panics are caught by the
//! agent loop and never touch the terminal.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind,
};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::app::App;
use crate::error::{AsterError, Result};
use crate::ui;

/// Run the interactive terminal UI until the user quits.
pub fn run_tui(mut app: App) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(AsterError::msg(
            "`aster chat` needs an interactive terminal. Use `aster run` for scripts and pipes.",
        ));
    }

    let terminate = Arc::new(AtomicBool::new(false));
    let mut signal_ids = Vec::new();
    for signal in [
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
        signal_hook::consts::SIGQUIT,
    ] {
        if let Ok(id) = signal_hook::flag::register(signal, Arc::clone(&terminate)) {
            signal_ids.push(id);
        }
    }

    // Worker panics are caught inside the agent loop; suppress their default
    // stderr output so the TUI is never corrupted. Main-thread panics restore
    // the terminal before the original hook prints.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        if thread.name() == Some("aster-agent") {
            return;
        }
        if thread.name() == Some("main") {
            restore_terminal_best_effort();
        }
        previous_hook(info);
    }));

    let guard = TerminalGuard::enter(app.config.mouse)?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)
        .map_err(|error| AsterError::msg(format!("cannot initialise terminal: {error}")))?;
    let mut dirty = true;
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    let mut last_tick = Instant::now();
    let mut result: Result<()> = Ok(());

    loop {
        if app.process_events() {
            dirty = true;
        }
        if terminate.load(Ordering::Relaxed) {
            app.should_quit = true;
        }

        // Input events: wait briefly so typing feels instant without busy
        // looping while idle.
        let had_event = app.active.is_some() || dirty;
        if event::poll(if had_event {
            Duration::from_millis(12)
        } else {
            Duration::from_millis(60)
        })
        .map_err(|error| AsterError::msg(format!("terminal input error: {error}")))?
        {
            loop {
                match event::read() {
                    Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                        app.handle_key(key);
                        dirty = true;
                    }
                    Ok(Event::Paste(text)) => {
                        app.handle_paste(&text);
                        dirty = true;
                    }
                    Ok(Event::Mouse(mouse)) if app.config.mouse => {
                        app.handle_mouse(mouse);
                        dirty = true;
                    }
                    Ok(Event::Resize(_, _)) => {
                        app.hit_regions = crate::app::HitRegions::default();
                        dirty = true;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        result = Err(AsterError::msg(format!("terminal input error: {error}")));
                        break;
                    }
                }
                if !event::poll(Duration::from_millis(0)).unwrap_or(false) {
                    break;
                }
            }
        }
        if result.is_err() {
            break;
        }

        if last_tick.elapsed() >= Duration::from_millis(80) {
            app.on_tick();
            last_tick = Instant::now();
            if app.active.is_some() || app.toast.is_some() {
                dirty = true;
            }
        }
        if app.should_quit {
            graceful_shutdown(&mut app);
            break;
        }

        let frame_interval = if app.active.is_some() {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(40)
        };
        if dirty && last_draw.elapsed() >= frame_interval {
            if let Err(error) = terminal.draw(|frame| ui::render(frame, &mut app)) {
                result = Err(AsterError::msg(format!("cannot draw interface: {error}")));
                break;
            }
            dirty = false;
            last_draw = Instant::now();
        }
    }

    graceful_shutdown(&mut app);
    drop(terminal);
    drop(guard);
    let _ = std::panic::take_hook();
    for id in signal_ids {
        signal_hook::low_level::unregister(id);
    }
    result
}

/// Cancel any running turn and give the worker a short window to kill child
/// processes and persist the session before the terminal closes.
fn graceful_shutdown(app: &mut App) {
    if app.active.is_none() {
        return;
    }
    app.cancel_active();
    let deadline = Instant::now() + Duration::from_millis(1800);
    while app.active.is_some() && Instant::now() < deadline {
        app.process_events();
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter(mouse: bool) -> Result<Self> {
        enable_raw_mode()
            .map_err(|error| AsterError::msg(format!("cannot enable raw mode: {error}")))?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen, EnableBracketedPaste) {
            let _ = disable_raw_mode();
            return Err(AsterError::msg(format!(
                "cannot enter alternate screen: {error}"
            )));
        }
        if mouse {
            // Mouse reporting is best-effort: terminals without support simply
            // ignore it, and the keyboard UI keeps working.
            let _ = execute!(stdout, EnableMouseCapture);
        }
        Ok(Self { active: true })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            restore_terminal_best_effort();
        }
    }
}

fn restore_terminal_best_effort() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        DisableMouseCapture,
        DisableBracketedPaste,
        Show,
        LeaveAlternateScreen
    );
    let _ = queue!(stdout, crossterm::cursor::Show);
    let _ = stdout.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_small_or_non_tty_is_rejected_cleanly() {
        // In unit tests stdin/stdout are not terminals; run_tui must refuse
        // before touching terminal modes.
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::config::Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let app = App::new(crate::config::Config::default(), paths, ws, None);
        let error = run_tui(app).unwrap_err().to_string();
        assert!(error.contains("interactive terminal"));
    }
}
