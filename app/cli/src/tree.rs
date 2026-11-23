use crate::{
    output::{Output, literal},
    report::device,
};
use isols_budget::{Basis, HubTt, Link, TtReport, model::is_high_speed};
use isols_usb::{Device, Kind, Snapshot};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
};

#[derive(Default)]
struct Bus<'a> {
    root: Option<&'a Device>,
    ports: BTreeSet<&'a str>,
}

struct ControllerGroup<'a> {
    path: Option<PathBuf>,
    buses: Vec<(&'a str, Bus<'a>)>,
}

#[derive(Serialize)]
struct Controller<'a> {
    id: Option<&'a str>,
    name: Option<&'a str>,
    root_hubs: Vec<String>,
}

#[derive(Serialize)]
struct RootHub<'a> {
    path: &'a str,
    bus: Option<u32>,
    controller: Option<&'a str>,
    device: Option<&'a Device>,
}

#[derive(Serialize)]
struct Port<'a> {
    path: &'a str,
    root_hub: &'a str,
    parent: &'a str,
    number: Option<u32>,
    device: Option<&'a Device>,
    link: Option<crate::report::LinkRow<'a>>,
}

fn path_order(path: &str) -> Vec<(Option<u32>, &str)> {
    path.split(['-', '.']).map(|part| (part.parse().ok(), part)).collect()
}

fn controllers(usb: &Snapshot) -> Vec<ControllerGroup<'_>> {
    let mut buses = BTreeMap::<_, Bus<'_>>::new();
    for d in usb.devices.values() {
        if let Some(bus) = d.path.strip_prefix("usb") {
            buses.entry(bus).or_default().root = Some(d);
        } else if let Some((bus, _)) = d.path.split_once('-') {
            let ports = &mut buses.entry(bus).or_default().ports;
            let mut path = d.path.as_str();
            // Hotplug can remove an ancestor during the scan. Retain the
            // observed descendant, but leave its missing ancestors unpopulated.
            while ports.insert(path) {
                let Some((parent, _)) = path.rsplit_once('.') else { break };
                path = parent;
            }
        }
    }

    let mut buses: Vec<_> = buses.into_iter().collect();
    buses.sort_by_key(|(bus, _)| bus.parse::<u32>().ok());
    let mut groups = Vec::<ControllerGroup<'_>>::new();
    for (number, bus) in buses {
        let path = bus.root.and_then(|root| root.controller.as_ref().map(PathBuf::from));
        if let Some(group) = path.as_ref().and_then(|p| groups.iter_mut().find(|g| g.path.as_ref() == Some(p))) {
            group.buses.push((number, bus));
        } else {
            groups.push(ControllerGroup {
                path,
                buses: vec![(number, bus)],
            });
        }
    }
    groups
}

fn average(us_per_ms: f64) -> String {
    let pct = us_per_ms / 10.0;
    if pct > 0.0 && pct < 0.005 {
        "<0.01%".to_owned()
    } else {
        format!("{pct:.2}%")
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Isochronous => "ISO",
        Kind::Interrupt => "INT",
        Kind::Bulk => "BULK",
    }
}

const DIRECTIONS: [(u8, &str); 2] = [(0x80, "IN"), (0, "OUT")];

// Sum the backend's already attributed time, preserving its basis. The Link
// subtotals themselves combine directions and stay unchanged for JSON.
fn periodic_demand(link: &Link, links: &BTreeMap<&str, &Link>, kind: Kind, direction: u8, incomplete: bool) -> Option<String> {
    let high_speed = link.speed_mbps.is_some_and(is_high_speed);
    let (mut modeled, mut payload) = (None, None);
    let (mut unknown, mut unknown_split) = (false, false);
    for c in link.contributors.iter().filter(|c| c.kind == kind && c.address & 0x80 == direction) {
        match c.basis {
            Basis::Modeled => *modeled.get_or_insert(0.0) += c.us,
            Basis::PayloadOnly => *payload.get_or_insert(0.0) += c.us,
            // Missing descriptors can make split timing unknown without
            // contributing even a payload lower bound.
            Basis::Unknown => {
                unknown = true;
                unknown_split |= high_speed && links.get(c.device.as_str()).is_some_and(|leaf| leaf.translator.is_some());
            }
        }
    }
    if modeled.is_none() && payload.is_none() && !unknown {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(modeled) = modeled.filter(|&us| us > 0.0 || (payload.is_none() && !unknown && !incomplete)) {
        parts.push(format!("avg {} modeled", average(modeled)));
    }
    if let Some(payload) = payload {
        parts.push(format!("{} payload-only lower bound", average(payload)));
    }
    if unknown || parts.is_empty() {
        parts.push(if parts.is_empty() { "average unknown" } else { "additional demand unknown" }.to_owned());
    }
    if unknown_split || (high_speed && payload.is_some()) {
        parts.push("split timing unknown".to_owned());
    } else if payload.is_some() {
        parts.push("timing unknown".to_owned());
    }
    Some(parts.join(" · "))
}

fn unknown_demand(only: Option<Kind>) -> String {
    match only {
        Some(Kind::Bulk) => "BULK endpoint count unknown".to_owned(),
        Some(kind) => format!("{} average unknown", kind_label(kind)),
        None => "endpoint demand unknown".to_owned(),
    }
}

fn link_demand(link: &Link, links: &BTreeMap<&str, &Link>, only: Option<Kind>, incomplete: bool) -> String {
    let shared_uplink = link.speed_mbps.is_some_and(is_high_speed) && (link.tt.is_some() || link.contributors.iter().any(|c| c.basis == Basis::PayloadOnly));
    let mut parts = Vec::new();
    for kind in [Kind::Isochronous, Kind::Interrupt, Kind::Bulk]
        .into_iter()
        .filter(|&kind| only.is_none_or(|selected| selected == kind))
    {
        for (direction, label) in DIRECTIONS {
            let demand = match kind {
                Kind::Bulk => {
                    let count = link.bulk_endpoints.iter().filter(|ep| ep.address & 0x80 == direction).count();
                    (count > 0).then(|| format!("{count} endpoint{}", if count == 1 { "" } else { "s" }))
                }
                _ => periodic_demand(link, links, kind, direction, incomplete),
            };
            if let Some(demand) = demand {
                parts.push(format!("{} {label} {demand}", kind_label(kind)));
            }
        }
    }
    let mut text = if !parts.is_empty() {
        parts.join(" | ")
    } else if incomplete {
        unknown_demand(only)
    } else {
        only.map_or_else(|| "no selected endpoints".to_owned(), |kind| format!("no {} endpoints", kind_label(kind)))
    };
    if shared_uplink {
        text.insert_str(0, "shared uplink · ");
    }
    if incomplete || link.unknown_total() != 0 {
        text.push_str(" · incomplete demand");
    }
    if let Some(tt) = &link.translator {
        let mode = links.get(tt.hub.as_str()).and_then(|hub| hub.hub_tt);
        let hub = literal(&tt.hub);
        match (mode, tt.port) {
            (Some(HubTt::Multi), Some(port)) => text.push_str(&format!(" · TT {hub} port {port}")),
            (Some(HubTt::Single), _) => text.push_str(&format!(" · TT {hub} shared")),
            _ => text.push_str(&format!(" · TT {hub} sharing unknown")),
        }
    }
    text
}

fn translator_demand(tt: &TtReport, only: Option<Kind>, incomplete: bool) -> Option<String> {
    if only == Some(Kind::Bulk) || tt.translators.is_empty() || tt.mode == HubTt::Unknown {
        // Do not show an assumed single schedule when the active mode is unknown.
        return None;
    }
    let loads = tt.translators.iter().map(|translator| {
        let label = translator.port.map_or_else(|| "shared".to_owned(), |port| format!("port {port}"));
        let demand = [
            (Kind::Isochronous, translator.iso_us, translator.iso_unknown),
            (Kind::Interrupt, translator.int_us, translator.int_unknown),
        ]
        .into_iter()
        .filter(|&(kind, _, _)| only.is_none_or(|selected| selected == kind))
        .map(|(kind, us, unknown)| {
            let demand = match (us > 0.0, unknown != 0) {
                (true, true) => format!("{} modeled + unknown", average(us)),
                (false, true) => "unknown".to_owned(),
                (false, false) if incomplete => "none modeled".to_owned(),
                (_, false) => format!("{} modeled", average(us)),
            };
            format!("{} {demand}", kind_label(kind))
        })
        .collect::<Vec<_>>()
        .join(" | ");
        format!("{label} {demand}")
    });
    let caveat = if incomplete { " · incomplete demand" } else { "" };
    Some(format!(
        "TT slow-side avg: {} (% of each translator's frame){caveat}",
        loads.collect::<Vec<_>>().join("; ")
    ))
}

/// `usb` is already projected to the selected kind when `only` is present.
pub fn show(out: &mut Output<'_>, usb: &Snapshot, only: Option<Kind>) -> io::Result<()> {
    match only {
        Some(Kind::Bulk) => out.heading("USB topology · selected BULK endpoint counts (utilization unknown)"),
        Some(kind) => out.heading(&format!(
            "USB topology · selected {} demand (average % of link time; peak/headroom unknown)",
            kind_label(kind)
        )),
        None => out.heading("USB topology · periodic averages (% of link time; peak/headroom unknown) and bulk endpoint counts"),
    }?;
    let groups = controllers(usb);
    if groups.is_empty() {
        return match only {
            Some(kind) => out.heading(&format!("No selected {} endpoints or incomplete devices found.", kind_label(kind))),
            None => out.heading("No USB devices found."),
        };
    }

    let links = isols_budget::links(usb);
    let links: BTreeMap<_, _> = links.iter().map(|link| (link.path.as_str(), link)).collect();
    for group in groups {
        let id = group.path.as_deref().map(|p| p.to_string_lossy());
        let name = group.path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy());
        let root_hubs = group.buses.iter().map(|(bus, _)| format!("usb{bus}")).collect();
        out.row(
            "controller",
            Controller {
                id: id.as_deref(),
                name: name.as_deref(),
                root_hubs,
            },
            || format!("Controller {}", literal(name.as_deref().unwrap_or("unknown"))),
        )?;
        for (bus, nodes) in group.buses {
            let root = format!("usb{bus}");
            out.row(
                "root_hub",
                RootHub {
                    path: &root,
                    bus: bus.parse().ok(),
                    controller: id.as_deref(),
                    device: nodes.root,
                },
                || {
                    let label = nodes.root.map_or_else(|| format!("{root} [not observed]"), device);
                    format!("  Root hub {label}")
                },
            )?;

            // Attribution cannot cross an unobserved segment. A reported
            // ancestor above a gap therefore has at most partial demand.
            let mut gaps_below = BTreeSet::new();
            for mut gap in nodes.ports.iter().copied().filter(|p| !usb.devices.contains_key(*p)) {
                while let Some((parent, _)) = gap.rsplit_once('.') {
                    gaps_below.insert(parent);
                    gap = parent;
                }
            }
            let mut ports: Vec<_> = nodes.ports.into_iter().collect();
            ports.sort_by_cached_key(|p| path_order(p));
            for path in ports {
                let (_, chain) = path.split_once('-').unwrap();
                let (parent, number, role) = match path.rsplit_once('.') {
                    Some((parent, number)) => (parent, number, "Hub port"),
                    None => (root.as_str(), chain, "Root port"),
                };
                let link = links.get(path).copied();
                let row = Port {
                    path,
                    root_hub: &root,
                    parent,
                    number: number.parse().ok(),
                    device: usb.devices.get(path),
                    link: link.map(crate::report::link_row),
                };
                out.row("port", &row, || {
                    let indent = "  ".repeat(2 + chain.matches('.').count());
                    let label = row.device.map_or_else(|| format!("{path} [not observed]"), device);
                    let incomplete = gaps_below.contains(path) || link.is_none_or(|link| !link.complete || link.includes_incomplete);
                    let demand = link.map_or_else(|| unknown_demand(only), |link| link_demand(link, &links, only, incomplete));
                    let mut line = format!("{indent}{role} {number} → {label} · {demand}");
                    if let Some(tt) = link.and_then(|link| translator_demand(link.tt.as_ref()?, only, incomplete)) {
                        line.push_str(&format!("\n{indent}  {tt}"));
                    }
                    line
                })?;
            }
        }
    }
    Ok(())
}
