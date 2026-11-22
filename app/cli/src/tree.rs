use crate::{
    output::{Output, literal},
    report::device,
};
use isols_budget::{Basis, HubTt, Link, TtReport};
use isols_usb::{Device, Snapshot};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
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

fn controller_path(index: &Path, root: &str) -> Option<PathBuf> {
    let physical_root = index.join(root).canonicalize().ok()?;
    let parent = physical_root.parent()?;
    // A flat fixture's root hubs are all children of the index. That does not
    // imply they share a controller. Live sysfs resolves to physical parents.
    (parent != index && physical_root.file_name()? == root).then(|| parent.to_owned())
}

fn controllers<'a>(usb: &'a Snapshot, sysfs: &Path) -> Vec<ControllerGroup<'a>> {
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
    let index = sysfs.canonicalize().ok();
    let mut groups = Vec::<ControllerGroup<'_>>::new();
    for (number, bus) in buses {
        let path = bus.root.and_then(|root| controller_path(index.as_deref()?, &root.path));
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

fn link_demand(link: &Link, links: &BTreeMap<&str, &Link>) -> String {
    let modeled = link.iso_modeled_us + link.int_modeled_us;
    let payload = link.iso_payload_us + link.int_payload_us;
    let partial = link.unknown_total() != 0 || !link.complete || link.includes_incomplete;
    let payload_only = link.contributors.iter().any(|c| c.basis == Basis::PayloadOnly);
    let split = link.speed_mbps == Some(480.0) && (payload_only || link.tt.is_some());
    let mut text = if split || payload_only {
        let mut summary = if split { "shared uplink · ".to_owned() } else { String::new() };
        if modeled > 0.0 {
            summary.push_str(&format!("avg {} modeled · ", average(modeled)));
        }
        if payload_only {
            summary.push_str(&format!("{} payload-only lower bound · ", average(payload)));
        }
        summary.push_str(if split { "split timing unknown" } else { "timing unknown" });
        summary
    } else if partial && modeled == 0.0 {
        "average unknown".to_owned()
    } else {
        format!("avg {}{}", average(modeled), if partial { " known" } else { "" })
    };
    if partial {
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

fn translator_demand(tt: &TtReport) -> Option<String> {
    if tt.translators.is_empty() || tt.mode == HubTt::Unknown {
        // Do not show an assumed single schedule when the active mode is unknown.
        return None;
    }
    let loads = tt.translators.iter().map(|translator| {
        let us = translator.iso_us + translator.int_us;
        let unknown = translator.iso_unknown + translator.int_unknown;
        let label = translator.port.map_or_else(|| "shared".to_owned(), |port| format!("port {port}"));
        let demand = match (unknown, us > 0.0) {
            (0, _) => average(us),
            (_, true) => format!("{} + unknown", average(us)),
            _ => "unknown".to_owned(),
        };
        format!("{label} {demand}")
    });
    Some(format!("TT slow-side avg: {} of each translator's frame", loads.collect::<Vec<_>>().join(", ")))
}

pub fn show(out: &mut Output<'_>, usb: &Snapshot, sysfs: &Path) -> io::Result<()> {
    out.heading("USB topology · selected periodic demand (average % of link time; peak/headroom unknown)")?;
    let groups = controllers(usb, sysfs);
    if groups.is_empty() {
        return out.heading("No USB devices found.");
    }

    let links = isols_budget::links(usb);
    let links: BTreeMap<_, _> = links.iter().map(|link| (link.path.as_str(), link)).collect();
    for group in groups {
        let id = group.path.as_deref().map(Path::to_string_lossy);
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
                    let demand = link.map_or_else(|| "average unknown".to_owned(), |link| link_demand(link, &links));
                    let mut line = format!("{indent}{role} {number} → {label} · {demand}");
                    if let Some(tt) = link.and_then(|link| link.tt.as_ref()).and_then(translator_demand) {
                        line.push_str(&format!("\n{indent}  {tt}"));
                    }
                    line
                })?;
            }
        }
    }
    Ok(())
}
