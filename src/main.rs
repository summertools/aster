//! `aster` binary entry point.

use std::process::ExitCode;

use clap::Parser;

use aster::cli::{run, Cli};
use aster::sanitize::{one_line, sanitize_text, truncate_chars};

fn main() -> ExitCode {
    #[cfg(unix)]
    {
        // Restore conventional CLI behaviour when stdout is closed early,
        // for example `aster models | head`.
        // SAFETY: setting a signal disposition before any threads exist.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }

    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            let message = truncate_chars(&one_line(&sanitize_text(&error.to_string())), 1000);
            eprintln!("aster: {message}");
            ExitCode::from(1)
        }
    }
}
