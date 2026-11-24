mod capture;
mod report;
mod watch;

use clap::{Parser, ValueEnum};
use isols_tracing::TraceArgs;
use std::{error::Error, num::NonZeroU32};

#[derive(Parser)]
#[command(about = "Watch PipeWire node activations via the native Profiler interface")]
struct Args {
    /// Literal substring of node.name (use --node '' for all running graphs).
    #[arg(long, default_value = "combine")]
    node: String,
    /// Capture window, in seconds. Works even when no graphs are active.
    #[arg(long)]
    seconds: Option<NonZeroU32>,
    /// Stream sparse, coalesced JSONL incidents until stopped.
    #[arg(long, conflicts_with = "format")]
    watch: bool,
    /// Graph timing output on stdout.
    #[arg(long, value_enum, default_value = "jsonl")]
    format: Format,
    #[command(flatten)]
    trace: TraceArgs,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Jsonl,
    Perfetto,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    args.trace.install()?;
    capture::run(args)
}
