mod screen;
mod view;

use clap::Parser;
use screen::{Dimensions, Screen};
use std::{
    io::{self, IsTerminal as _, Write as _},
    num::NonZeroU64,
    path::PathBuf,
    process::ExitCode,
    thread,
    time::Duration,
};

#[derive(Parser)]
#[command(
    version,
    about = "Rank USB links by estimated average periodic time using the native Bombshell renderer",
    after_help = "The percentage is of total link time, not measured traffic or available scheduler headroom. \
        Links without a complete estimate are marked unknown and sort after known estimates; \
        an 'accounted' amount may include payload-only lower bounds. usbN identifies a controller attachment.\n\n\
        Frames append as plain text even on a terminal; no screen clearing, raw mode, or alternate screen. \
        Redirected output uses the requested size; a terminal can make the view smaller. \
        A trailing ~ marks a shortened line.\n\n\
        Example: isols-tty --watch --interval-ms 500 --rows 12"
)]
struct Cli {
    /// Read Linux USB devices from this directory (or a sysfs fixture).
    #[arg(long, default_value = "/sys/bus/usb/devices", value_name = "DIR")]
    sysfs: PathBuf,
    /// Scan repeatedly and append a frame only when the visible view changes. Ctrl-C stops.
    #[arg(long)]
    watch: bool,
    /// Delay in milliseconds after each watch scan.
    #[arg(long, default_value = "1000", requires = "watch", value_name = "MS")]
    interval_ms: NonZeroU64,
    /// Stop watching after this many scans, including the initial one.
    #[arg(long, requires = "watch", value_name = "N")]
    count: Option<NonZeroU64>,
    /// Maximum number of link rows (1–32).
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=32))]
    rows: u16,
    /// Maximum frame width in columns (16–120).
    #[arg(long, default_value_t = 80, value_parser = clap::value_parser!(u16).range(16..=120))]
    width: u16,
}

impl Cli {
    fn run(&self) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        let tty = stdout.is_terminal();
        let mut screen = Screen::default();
        let mut remaining = if self.watch { self.count.map(NonZeroU64::get) } else { Some(1) };
        loop {
            let snapshot = isols_linux::scan(&self.sysfs).map_err(|err| io::Error::new(err.kind(), format!("scan {:?}: {err}", self.sysfs)))?;
            let window = if tty { rustix::termios::tcgetwinsize(&stdout).ok() } else { None };
            let size = Dimensions::new(self.width, self.rows, window);
            let lines = view::ranked(isols_budget::links(&snapshot), snapshot.warnings.len(), size);
            if screen.draw(size, lines, &mut stdout)? {
                stdout.flush()?;
            }
            if let Some(left) = &mut remaining {
                *left -= 1;
                if *left == 0 {
                    return Ok(());
                }
            }
            thread::sleep(Duration::from_millis(self.interval_ms.get()));
        }
    }
}

fn main() -> ExitCode {
    match Cli::parse().run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("isols-tty: {err}");
            ExitCode::FAILURE
        }
    }
}
