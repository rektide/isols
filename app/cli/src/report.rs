use crate::{
    Sample,
    output::{Output, literal},
};
use isols_alsa::Stream;
use isols_budget::{Basis, HubTt, Link};
use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};
use serde::Serialize;
use std::io;

pub fn opt<T: std::fmt::Display>(n: Option<T>) -> String {
    n.map_or_else(|| "unknown".to_owned(), |n| n.to_string())
}

pub fn device(d: &Device) -> String {
    let hub = match (d.tt, d.max_ports, d.speed_mbps) {
        _ if d.path.starts_with("usb") => "",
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

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Isochronous => "ISO",
        Kind::Interrupt => "INT",
        Kind::Bulk => "BULK",
    }
}

pub fn endpoint(ep: &Endpoint) -> String {
    let capacity = match ep.kind {
        Kind::Bulk => format!("{} B max packet; no periodic reservation", opt(ep.max_packet_bytes())),
        _ => format!("up to {} B / {} µs", opt(ep.bytes), opt(ep.interval_us)),
    };
    format!(
        "cfg {} if {} alt {} ep {:02x} {} {}: {capacity}",
        ep.configuration,
        ep.interface,
        ep.alternate,
        ep.address,
        kind_label(ep.kind),
        ep.direction()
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

pub fn endpoints(out: &mut Output<'_>, s: &Sample, only: Option<&str>, kind: Option<Kind>) -> io::Result<()> {
    out.heading("Selected endpoints · ISO/INT: bytes per interval · BULK: bytes per packet")?;
    let mut count = 0;
    for d in s
        .usb
        .devices
        .values()
        .filter(|d| !d.path.starts_with("usb") && only.is_none_or(|p| p == d.path))
    {
        for ep in d.endpoints.iter().filter(|ep| kind.is_none_or(|k| k == ep.kind)) {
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
        out.heading("No matching selected endpoints found.")?;
    }
    for stream in s.streams.iter().filter(|s| only.is_none_or(|p| p == s.path)) {
        out.row("pcm", stream, || pcm(stream))?;
    }
    Ok(())
}

fn on_route(link: &str, port: &str) -> bool {
    port == link || port.strip_prefix(link).is_some_and(|rest| rest.starts_with('.'))
}

/// A total only when all traversing demand has a model. Keep the typed
/// subtotals and contributions even when no defensible total exists.
#[derive(Serialize)]
pub struct LinkRow<'a> {
    #[serde(flatten)]
    link: &'a Link,
    estimated_us_per_ms: Option<f64>,
    estimated_pct_of_link: Option<f64>,
    estimated_pct_of_periodic_allowance: Option<f64>,
}

pub fn link_row(l: &Link) -> LinkRow<'_> {
    let complete_model = l.complete && !l.includes_incomplete && l.unknown_total() == 0 && l.contributors.iter().all(|c| c.basis == Basis::Modeled);
    let total = complete_model.then_some(l.iso_modeled_us + l.int_modeled_us);
    LinkRow {
        link: l,
        estimated_us_per_ms: total,
        estimated_pct_of_link: total.map(|us| us / 10.),
        estimated_pct_of_periodic_allowance: total.zip(l.periodic_budget_us_per_frame).map(|(us, budget)| us / budget * 100.),
    }
}

fn link(out: &mut Output<'_>, l: &Link) -> io::Result<()> {
    let row = link_row(l);
    out.row("link", &row, || {
        use std::fmt::Write as _;
        let mut text = format!(
            "{}  {} Mb/s  {}\n  ",
            l.path,
            opt(l.speed_mbps),
            literal(l.product.as_deref().unwrap_or("(unnamed)"))
        );
        if let Some(us) = row.estimated_us_per_ms {
            write!(&mut text, "periodic {us:.2} µs/ms ({:.2}% of link time", us / 10.).unwrap();
            if let Some(percent) = row.estimated_pct_of_periodic_allowance {
                write!(&mut text, ", {percent:.2}% of periodic allowance").unwrap();
            }
            text.push(')');
        } else {
            text.push_str("total periodic reservation unknown");
        }
        write!(&mut text, " · modeled ISO {:.2}, INT {:.2} µs/ms", l.iso_modeled_us, l.int_modeled_us).unwrap();
        if l.contributors.iter().any(|c| c.basis == Basis::PayloadOnly) {
            write!(&mut text, " · payload alone ISO {:.2}, INT {:.2} µs/ms", l.iso_payload_us, l.int_payload_us).unwrap();
        }
        if !l.complete || l.includes_incomplete {
            text.push_str(" · incomplete snapshot");
        }
        if let Some(tt) = &l.tt {
            for group in &tt.translators {
                let name = match tt.mode {
                    HubTt::Single => "shared TT".to_owned(),
                    HubTt::Multi => format!("TT for port {}", opt(group.port)),
                    HubTt::Unknown => "TT sharing unknown".to_owned(),
                };
                write!(&mut text, "\n  {name}: {}", group.devices.join(", ")).unwrap();
            }
        }
        for c in &l.contributors {
            let time = match c.basis {
                Basis::Modeled => format!("{:.2} µs/ms modeled", c.us),
                Basis::PayloadOnly => format!("{:.2} µs/ms payload alone; reservation unknown", c.us),
                Basis::Unknown => "unknown".to_owned(),
            };
            write!(
                &mut text,
                "\n    {} if {} alt {} ep {:02x} {} {}: {} B / {} µs → {time}",
                c.device,
                c.interface,
                c.alternate,
                c.address,
                kind_label(c.kind),
                c.direction,
                opt(c.bytes),
                opt(c.interval_us)
            )
            .unwrap();
        }
        for ep in &l.bulk_endpoints {
            write!(
                &mut text,
                "\n    {} if {} alt {} ep {:02x} BULK {}: {} B max packet",
                ep.device,
                ep.interface,
                ep.alternate,
                ep.address,
                ep.direction,
                opt(ep.packet_bytes)
            )
            .unwrap();
            if let Some(us) = ep.payload_us_per_max_packet {
                write!(&mut text, " → {us:.2} µs/full packet (payload alone)").unwrap();
            }
        }
        text
    })
}

pub fn links(out: &mut Output<'_>, s: &Snapshot) -> io::Result<()> {
    out.heading("Endpoints by link · ranked by periodic demand (Linux USB 2 model, per 1 ms; peak/headroom unknown)\nBULK times are per full packet; bulk has no recurring reservation.")?;
    let links = isols_budget::links(s);
    if links.is_empty() {
        out.heading("No physical USB links found.")?;
    }
    for l in links {
        link(out, &l)?;
    }
    Ok(())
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
    endpoints(out, s, Some(path), None)?;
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
