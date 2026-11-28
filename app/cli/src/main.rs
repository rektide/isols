mod filter;
mod output;
mod report;
mod sharing;
mod tree;
mod tree_tt;
mod watch;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use isols_alsa::Stream;
use isols_usb::{Kind, Snapshot};
use output::Output;
use std::{
    env,
    io::{self, Write},
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

#[derive(Parser)]
#[command(version, about = "Trace selected USB endpoints and periodic demand to the links that carry them")]
struct Cli {
    /// Presentation for stdout.
    #[arg(long, global = true, value_enum, default_value = "human")]
    format: Format,
    /// Linux USB bus device directory (or a sysfs fixture).
    #[arg(long, global = true, default_value = "/sys/bus/usb/devices")]
    sysfs: PathBuf,
    /// ALSA proc directory for active hardware formats.
    #[arg(long, global = true, default_value = "/proc/asound")]
    asound: PathBuf,
    /// Skip optional ALSA enrichment.
    #[arg(long, global = true)]
    no_audio: bool,
    #[command(subcommand)]
    command: Option<View>,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Format {
    Human,
    Jsonl,
}

#[derive(Clone, Copy, ValueEnum)]
enum TransferKind {
    /// Isochronous transfers.
    Iso,
    /// Interrupt transfers.
    Int,
    /// Bulk transfers (no periodic reservation).
    Bulk,
}

impl From<TransferKind> for Kind {
    fn from(kind: TransferKind) -> Self {
        match kind {
            TransferKind::Iso => Self::Isochronous,
            TransferKind::Int => Self::Interrupt,
            TransferKind::Bulk => Self::Bulk,
        }
    }
}

const DEFAULT_THRESHOLD_PCT: f64 = 1.0;

fn threshold_pct(value: &str) -> Result<f64, &'static str> {
    value
        .strip_suffix('%')
        .unwrap_or(value)
        .parse::<f64>()
        .ok()
        .filter(|pct| pct.is_finite() && *pct >= 0.0)
        .ok_or("expected a finite, non-negative percentage (e.g. 0.5 or 0.5%)")
}

#[derive(Subcommand)]
enum View {
    /// Rank physical links by estimated periodic time.
    Links,
    /// Compare shared USB links between occupied or vacant ports (use paths from the tree).
    Share {
        #[arg(value_name = "REFERENCE")]
        reference: String,
        #[arg(required = true, value_name = "PORT")]
        ports: Vec<String>,
    },
    /// Show per-link demand on the USB topology (default human view).
    Tree {
        /// Show only routes for this transfer kind, keeping incomplete devices visible.
        #[arg(long, value_enum)]
        only: Option<TransferKind>,
        /// Minimum ISO percentage of link time per direction in the human tree (0 shows all nonzero values).
        #[arg(long, value_name = "PCT", default_value_t = DEFAULT_THRESHOLD_PCT, value_parser = threshold_pct)]
        iso_threshold: f64,
        /// Minimum INT percentage of link time per direction in the human tree (0 shows all nonzero values).
        #[arg(long, value_name = "PCT", default_value_t = DEFAULT_THRESHOLD_PCT, value_parser = threshold_pct)]
        int_threshold: f64,
        /// Include endpoint counts beside each human-readable periodic percentage.
        #[arg(long)]
        count: bool,
        /// Separate modeled transaction time from payload-only bounds in the human tree.
        #[arg(long)]
        breakdown: bool,
        /// Hide vacant port numbers, empty root hubs, and controllers with no attached USB devices.
        #[arg(long)]
        hide_empty: bool,
    },
    /// List selected ISO, interrupt and bulk endpoints, with optional PCM details.
    Endpoints {
        /// List endpoints of this kind only (omit PCM details).
        #[arg(long, value_enum)]
        only: Option<TransferKind>,
    },
    /// Trace a device, optionally comparing a vacant port at the same device speed.
    Explain {
        path: String,
        #[arg(long, value_name = "PORT")]
        if_moved_to: Option<String>,
    },
    /// Print an initial snapshot, then only device, stream, and diagnostic changes.
    Watch {
        /// Delay after each scan.
        #[arg(long, default_value = "1000")]
        interval_ms: NonZeroU64,
        /// Stop after this many snapshots (including the initial one).
        #[arg(long)]
        count: Option<NonZeroU64>,
    },
    /// Write shell completions.
    Completions { shell: clap_complete::Shell },
}

#[derive(Default)]
struct Sample {
    usb: Snapshot,
    streams: Vec<Stream>,
}

impl Cli {
    fn sample(&self, audio: bool) -> io::Result<Sample> {
        let mut usb = isols_linux::scan(&self.sysfs).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", self.sysfs.display())))?;
        let streams = if audio && !self.no_audio {
            isols_alsa::streams(&self.asound, &self.sysfs).unwrap_or_else(|err| {
                usb.warnings.push(format!("PCM data unavailable ({}): {err}", self.asound.display()));
                Vec::new()
            })
        } else {
            Vec::new()
        };
        usb.warnings.sort();
        usb.warnings.dedup();
        Ok(Sample { usb, streams })
    }

    fn run(&self) -> io::Result<()> {
        let mut stdout = io::BufWriter::new(io::stdout().lock());
        let view = self.command.as_ref().unwrap_or(match self.format {
            Format::Human => &View::Tree {
                only: None,
                iso_threshold: DEFAULT_THRESHOLD_PCT,
                int_threshold: DEFAULT_THRESHOLD_PCT,
                count: false,
                breakdown: false,
                hide_empty: false,
            },
            Format::Jsonl => &View::Links,
        });
        if let View::Completions { shell } = view {
            clap_complete::generate(*shell, &mut Cli::command(), "isols", &mut stdout);
            return stdout.flush();
        }
        let mut out = Output::new(self.format, &mut stdout);
        if let View::Watch { interval_ms, count } = view {
            let mut previous = Sample::default();
            for i in 1..=count.map_or(u64::MAX, NonZeroU64::get) {
                let current = self.sample(true)?;
                watch::changes(&mut out, i, &previous, &current)?;
                out.flush()?;
                previous = current;
                if count.is_some_and(|n| n.get() == i) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(interval_ms.get()));
            }
            return Ok(());
        }
        let audio = match view {
            View::Tree { .. } => self.format == Format::Human,
            View::Endpoints { only: None } | View::Explain { .. } => true,
            _ => false,
        };
        let mut sample = self.sample(audio)?;
        for msg in &sample.usb.warnings {
            out.warning(msg)?;
        }
        match view {
            View::Links => report::links(&mut out, &sample.usb)?,
            View::Share { reference, ports } => sharing::show(&mut out, &sample.usb, reference, ports)?,
            View::Tree {
                only,
                iso_threshold,
                int_threshold,
                count,
                breakdown,
                hide_empty,
            } => {
                let kind = only.map(Kind::from);
                let human = (self.format == Format::Human).then(|| {
                    let full = isols_budget::links(&sample.usb);
                    (tree_tt::Badges::new(&sample.usb, &full), full)
                });
                let (badges, full) = human.unzip();
                let links = if let Some(kind) = kind {
                    filter::by_kind(&mut sample.usb, kind);
                    isols_budget::links(&sample.usb)
                } else {
                    full.unwrap_or_else(|| isols_budget::links(&sample.usb))
                };
                tree::show(
                    &mut out,
                    &sample.usb,
                    &links,
                    &sample.streams,
                    badges.as_ref(),
                    tree::Options {
                        only: kind,
                        threshold_pct: [*iso_threshold, *int_threshold],
                        count: *count,
                        breakdown: *breakdown,
                        hide_empty: *hide_empty,
                    },
                    &isols_linux::pci::controllers(&sample.usb, (!hide_empty && kind.is_none()).then_some(self.sysfs.as_path())),
                )?;
            }
            View::Endpoints { only } => report::endpoints(&mut out, &sample, None, only.map(Kind::from))?,
            View::Explain { path, if_moved_to } => report::explain(&mut out, &sample, path, if_moved_to.as_deref())?,
            _ => unreachable!(),
        }
        out.flush()
    }
}

fn main() -> ExitCode {
    let mut args: Vec<_> = env::args_os().collect();
    if let Some(name) = args.first().and_then(|arg| Path::new(arg).file_name()) {
        let name = name.to_string_lossy();
        // If multiple names match, prefer tree, then explain, then watch.
        if let Some(view) = ["tree", "explain", "watch"].into_iter().find(|&view| name.contains(view)) {
            // Show the equivalent `isols <view>` usage, not `<alias> <view>`.
            args[0] = "isols".into();
            args.insert(1, view.into());
        }
    }
    match Cli::parse_from(args).run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("isols: {e}");
            ExitCode::FAILURE
        }
    }
}
