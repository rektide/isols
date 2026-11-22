use crate::{
    output::{Output, literal},
    report::device,
};
use isols_usb::Snapshot;
use std::io;

/// Sort by numeric bus and port chain; root precedes children at every depth.
fn location(path: &str) -> Vec<u32> {
    path.trim_start_matches("usb").split(['-', '.']).filter_map(|s| s.parse().ok()).collect()
}

pub fn show(out: &mut Output<'_>, usb: &Snapshot) -> io::Result<()> {
    out.heading("USB port tree · negotiated speed and active hub mode")?;
    let mut devices: Vec<_> = usb.devices.values().collect();
    devices.sort_by_cached_key(|d| location(&d.path));
    if devices.is_empty() {
        out.heading("No USB devices found.")?;
    }
    for d in devices {
        out.row("device", d, || {
            let indent = "  ".repeat(location(&d.path).len().saturating_sub(1));
            let controller = if d.path.starts_with("usb") {
                format!("  controller {}", literal(d.controller.as_deref().unwrap_or("unknown")))
            } else {
                String::new()
            };
            format!("{indent}{}{controller}", device(d))
        })?;
    }
    Ok(())
}
