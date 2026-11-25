mod capture;
mod devices;
mod report;
mod watch;

use clap::{Parser, ValueEnum};
use isols_tracing::TraceArgs;
use std::{error::Error, num::NonZeroU32};

#[derive(Parser)]
#[command(about = "Observe PipeWire graph timing and negotiated audio device formats")]
struct Args {
    /// Literal substring of node.name (default: 'combine' for timing, all for --devices).
    #[arg(long, default_value = "combine", default_value_if("devices", "true", ""))]
    node: String,
    /// Report current formats of device-backed audio sinks and sources as JSONL, then exit.
    #[arg(long, conflicts_with_all = ["watch", "seconds", "format"])]
    devices: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_snapshot_defaults_to_all_nodes_without_changing_capture_defaults() {
        assert_eq!(Args::try_parse_from(["observe"]).unwrap().node, "combine");
        assert_eq!(Args::try_parse_from(["observe", "--devices"]).unwrap().node, "");
        assert_eq!(Args::try_parse_from(["observe", "--devices", "--node", "usb"]).unwrap().node, "usb");
        for args in [["--watch"].as_slice(), &["--seconds", "1"], &["--format", "perfetto"]] {
            assert!(Args::try_parse_from(["observe", "--devices"].into_iter().chain(args.iter().copied())).is_err());
        }
    }
}
