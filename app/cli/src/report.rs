use crate::{
    Sample,
    output::{Output, literal},
};
use isols_alsa::Stream;
use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};
use serde::Serialize;
use std::io;

pub fn opt<T: std::fmt::Display>(n: Option<T>) -> String {
    n.map_or_else(|| "unknown".to_owned(), |n| n.to_string())
}

pub fn device(d: &Device) -> String {
    let hub = match (d.tt, d.max_ports, d.speed_mbps) {
        (Some(TtMode::Multi), ..) => "  TT per port",
        (Some(TtMode::Single), ..) => "  shared TT",
        (None, Some(1..), Some(480.0)) if !d.path.starts_with("usb") => "  TT mode unknown",
        _ => "",
    };
    format!(
        "{}  {} Mb/s  {}{}{}",
        d.path,
        opt(d.speed_mbps),
        literal(d.product.as_deref().unwrap_or("(unnamed)")),
        hub,
        if d.complete { "" } else { "  [incomplete]" }
    )
}

pub fn endpoint(ep: &Endpoint) -> String {
    format!(
        "cfg {} if {} alt {} ep {:02x} {} {}: up to {} B / {} µs",
        ep.configuration,
        ep.interface,
        ep.alternate,
        ep.address,
        ep.direction(),
        match ep.kind {
            Kind::Isochronous => "ISO",
            Kind::Interrupt => "INT",
        },
        opt(ep.bytes),
        opt(ep.interval_us)
    )
}

pub fn pcm(stream: &Stream) -> String {
    format!(
        "{} {} {}: {} Hz × {} ch {} = {} B/ms nominal PCM",
        stream.path,
        literal(&stream.pcm),
        literal(&stream.direction),
        stream.rate_hz,
        stream.channels,
        literal(&stream.format),
        opt(stream.bytes_per_ms)
    )
}

#[derive(Serialize)]
struct Selected<'a> {
    path: &'a str,
    product: Option<&'a str>,
    direction: &'static str,
    #[serde(flatten)]
    endpoint: &'a Endpoint,
}

pub fn endpoints(out: &mut Output<'_>, s: &Sample, only: Option<&str>) -> io::Result<()> {
    out.heading("Selected periodic endpoints · maximum payload per service interval")?;
    let mut count = 0;
    for d in s
        .usb
        .devices
        .values()
        .filter(|d| !d.path.starts_with("usb") && only.is_none_or(|p| p == d.path))
    {
        for ep in &d.endpoints {
            out.row(
                "endpoint",
                Selected {
                    path: &d.path,
                    product: d.product.as_deref(),
                    direction: ep.direction(),
                    endpoint: ep,
                },
                || format!("{}  {}  {}", d.path, endpoint(ep), literal(d.product.as_deref().unwrap_or(""))),
            )?;
            count += 1;
        }
    }
    if count == 0 {
        out.heading("No selected periodic endpoints found.")?;
    }
    for stream in s.streams.iter().filter(|s| only.is_none_or(|p| p == s.path)) {
        out.row("pcm", stream, || pcm(stream))?;
    }
    Ok(())
}

fn on_route(link: &str, port: &str) -> bool {
    port == link || port.strip_prefix(link).is_some_and(|rest| rest.starts_with('.'))
}

pub fn explain(out: &mut Output<'_>, s: &Sample, path: &str, to: Option<&str>) -> io::Result<()> {
    let device = s
        .usb
        .devices
        .get(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("unknown device {path}")))?;
    if path.starts_with("usb") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "select a device on a port, not a root hub"));
    }
    let moved = to
        .map(|dest| isols_budget::moved(&s.usb, path, dest))
        .transpose()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    out.scenario = Some("current");
    out.row("device", device, || format!("Current: {}", self::device(device)))?;
    endpoints(out, s, Some(path))?;
    // Include the destination's current uplink as a baseline, and show what
    // remains on the original uplink once the device has left.
    let affected = |p: &str| on_route(p, path) || to.is_some_and(|dest| on_route(p, dest));
    out.heading("Current links on the compared routes (totals include other devices)")?;
    for l in isols_budget::links(&s.usb).into_iter().filter(|l| affected(&l.path)) {
        link(out, &l)?;
    }
    if !path.contains('.') {
        out.heading("Direct root port: no external translator or hub uplink.")?;
    }
    if let (Some(dest), Some(moved)) = (to, moved) {
        out.scenario = Some("hypothetical");
        out.row(
            "move",
            serde_json::json!({"from":path,"to":dest,"device_speed_and_setting":"unchanged"}),
            || format!("Hypothetical move: {path} → {dest} (same negotiated speed and selected endpoints)"),
        )?;
        for l in isols_budget::links(&moved).into_iter().filter(|l| affected(&l.path)) {
            link(out, &l)?;
        }
        if !dest.contains('.') {
            out.heading("Direct root port: no external translator or hub uplink.")?;
        }
    }
    Ok(())
}
