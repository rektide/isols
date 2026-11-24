//! Launch-time subscriber selection for binaries. Flatten `TraceArgs` into the
//! application's Clap parser, then call `install` once in main, before workers.

use clap::{Args, ValueEnum};
use std::error::Error;
use tracing_subscriber::{fmt::format::FmtSpan, layer::SubscriberExt};

#[derive(Args, Debug)]
pub struct TraceArgs {
    /// Backend for this process's spans (separate from report output).
    #[arg(long, value_enum, env = "ISOLS_TRACE", default_value = "off")]
    pub trace: Backend,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Backend {
    Off,
    Stderr,
    #[cfg(feature = "tracy")]
    Tracy,
}

impl TraceArgs {
    pub fn install(&self) -> Result<(), Box<dyn Error>> {
        match self.trace {
            Backend::Off => (),
            Backend::Stderr => {
                let fmt = tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_span_events(FmtSpan::CLOSE);
                tracing::subscriber::set_global_default(tracing_subscriber::registry().with(fmt))?;
            }
            #[cfg(feature = "tracy")]
            Backend::Tracy => {
                let layer = tracing_tracy::TracyLayer::default();
                tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))?;
            }
        }
        Ok(())
    }
}
