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
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, Event, KeyEventKind,
};
use crossterm::style::Print;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::app::App;
use crate::error::{AsterError, Result};
use crate::ui;

/// Enable button press/release + SGR coordinates only. Crossterm's
/// `EnableMouseCapture` also turns on `?1003h` any-motion tracking, which
/// floods the event loop with hover motion events; clicks, wheel, and drag
/// selection do not need it.
const MOUSE_CAPTURE_SEQUENCE: &str = "\x1b[?1000h\x1b[?1006h";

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
    // crossterm's event source normally synthesises Resize events, but our
    // idle wait uses poll(2) directly so we track SIGWINCH ourselves too.
    let resize = Arc::new(AtomicBool::new(false));
    if let Ok(id) = signal_hook::flag::register(signal_hook::consts::SIGWINCH, Arc::clone(&resize))
    {
        signal_ids.push(id);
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
        if resize.swap(false, Ordering::Relaxed) {
            app.hit_regions = crate::app::HitRegions::default();
            dirty = true;
        }
        if terminate.load(Ordering::Relaxed) {
            app.should_quit = true;
        }
        if app.should_quit {
            graceful_shutdown(&mut app);
            break;
        }

        // Wait for terminal input with our own poll(2) wrapper. crossterm's
        // poll() spins at 100% CPU when the terminal/PTY disappears (its
        // event source ignores EOF/EIO and immediately retries read), so we
        // detect POLLHUP/POLLERR first and exit cleanly instead.
        let wait_ms = if app.active.is_some() || dirty {
            12
        } else if app.toast.is_some() {
            80
        } else {
            100
        };
        match wait_for_stdin(Duration::from_millis(wait_ms)) {
            Ok(StdinWait::Closed) => {
                // The terminal went away (closed window/tab, SSH drop, hung-up
                // PTY). Exit immediately instead of spinning as an orphan.
                app.should_quit = true;
            }
            Ok(StdinWait::Readable) => {
                let mut handled = 0usize;
                loop {
                    // Never call crossterm::event::poll on a hung-up terminal.
                    if matches!(wait_for_stdin(Duration::ZERO), Ok(StdinWait::Closed)) {
                        app.should_quit = true;
                        break;
                    }
                    let available = match event::poll(Duration::ZERO) {
                        Ok(available) => available,
                        Err(error) => {
                            result = Err(AsterError::msg(format!("terminal input error: {error}")));
                            break;
                        }
                    };
                    if !available {
                        break;
                    }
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
                            if app.handle_mouse(mouse) {
                                dirty = true;
                            }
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
                    handled += 1;
                    if handled >= 512 {
                        // Bound one batch so continuous mouse/scroll floods
                        // cannot starve rendering or shutdown checks.
                        break;
                    }
                }
            }
            Ok(StdinWait::Timeout) => {}
            Err(error) => {
                result = Err(AsterError::msg(format!("terminal input error: {error}")));
            }
        }
        if result.is_err() {
            break;
        }
        if resize.swap(false, Ordering::Relaxed) {
            app.hit_regions = crate::app::HitRegions::default();
            dirty = true;
        }
        if terminate.load(Ordering::Relaxed) {
            app.should_quit = true;
        }
        if app.should_quit {
            graceful_shutdown(&mut app);
            break;
        }

        if last_tick.elapsed() >= Duration::from_millis(80) {
            let had_toast = app.toast.is_some();
            app.on_tick();
            last_tick = Instant::now();
            // Also redraw on the tick that clears an expired toast.
            if app.active.is_some() || had_toast {
                dirty = true;
            }
        }

        let frame_interval = if app.active.is_some() {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(40)
        };
        if dirty && last_draw.elapsed() >= frame_interval {
            if let Err(error) = terminal.draw(|frame| ui::render(frame, &mut app)) {
                // A closed terminal window/tab commonly surfaces as EIO or
                // EPIPE here; treat it as a clean hangup instead of a crash.
                let terminal_gone = matches!(wait_for_stdin(Duration::ZERO), Ok(StdinWait::Closed))
                    || matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::NotConnected
                            | io::ErrorKind::WriteZero
                    );
                if terminal_gone {
                    app.should_quit = true;
                    break;
                }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StdinWait {
    Readable,
    Timeout,
    Closed,
}

/// Wait for terminal input without crossterm's EOF spin. `Closed` means the
/// terminal hung up or errored (window/tab closed, SSH dropped, PTY gone).
#[cfg(unix)]
fn wait_for_stdin(timeout: Duration) -> io::Result<StdinWait> {
    wait_for_fd(libc::STDIN_FILENO, timeout)
}

#[cfg(unix)]
fn wait_for_fd(fd: libc::c_int, timeout: Duration) -> io::Result<StdinWait> {
    let timeout_ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    let mut fds = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `fds` is a valid pollfd array with nfds = 1 for the duration of
    // the call; libc::poll does not retain the pointer.
    let ready = unsafe { libc::poll(&raw mut fds, 1, timeout_ms) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            // Let the caller re-check signal flags and timers.
            return Ok(StdinWait::Timeout);
        }
        return Err(error);
    }
    if ready == 0 {
        return Ok(StdinWait::Timeout);
    }
    if fds.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        return Ok(StdinWait::Closed);
    }
    if fds.revents & libc::POLLIN != 0 {
        return Ok(StdinWait::Readable);
    }
    Ok(StdinWait::Timeout)
}

#[cfg(not(unix))]
fn wait_for_stdin(timeout: Duration) -> io::Result<StdinWait> {
    if event::poll(timeout)? {
        Ok(StdinWait::Readable)
    } else {
        Ok(StdinWait::Timeout)
    }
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
            // Report button press/release and SGR coordinates only. We
            // intentionally omit `?1003h` any-motion tracking (enabled by
            // crossterm's EnableMouseCapture) so hover events cannot flood the
            // event loop and burn CPU; clicks and wheel events still work.
            let _ = execute!(stdout, Print(MOUSE_CAPTURE_SEQUENCE));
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

    #[cfg(unix)]
    #[test]
    fn wait_for_stdin_detects_data_timeout_and_hangup() {
        use std::io::{Read, Write};
        use std::os::unix::io::AsRawFd;
        use std::os::unix::net::UnixStream;

        let (receiver, sender) = UnixStream::pair().unwrap();
        let fd = receiver.as_raw_fd();
        assert_eq!(wait_for_fd(fd, Duration::ZERO).unwrap(), StdinWait::Timeout);
        (&sender).write_all(b"x").unwrap();
        assert_eq!(
            wait_for_fd(fd, Duration::from_millis(200)).unwrap(),
            StdinWait::Readable
        );
        let mut byte = [0u8; 1];
        (&receiver).read_exact(&mut byte).unwrap();
        drop(sender);
        assert_eq!(
            wait_for_fd(fd, Duration::from_millis(200)).unwrap(),
            StdinWait::Closed
        );
    }

    #[test]
    fn mouse_capture_enables_clicks_and_sgr_without_hover_tracking() {
        assert!(MOUSE_CAPTURE_SEQUENCE.contains("?1000h"));
        assert!(MOUSE_CAPTURE_SEQUENCE.contains("?1006h"));
        assert!(!MOUSE_CAPTURE_SEQUENCE.contains("?1003h"));
        assert!(!MOUSE_CAPTURE_SEQUENCE.contains("?1002h"));
    }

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
