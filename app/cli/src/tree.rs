use crate::{
    output::{Output, literal},
    tree_tt::Badges,
};
use isols_alsa::{Stream, format_bit_depth};
use isols_budget::{Basis, Link};
use isols_usb::{Device, Kind, Snapshot};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};

#[derive(Clone, Copy)]
pub struct Options {
    pub hide_empty: bool,
    pub only: Option<Kind>,
    pub threshold_pct: [f64; 2], // ISO, INT
    pub count: bool,
    pub breakdown: bool,
}

#[derive(Default)]
struct Bus<'a> {
    root: Option<&'a Device>,
    ports: BTreeSet<&'a str>,
}

struct Group<'a> {
    id: Option<&'a str>,
    buses: Vec<(&'a str, Bus<'a>)>,
}

#[derive(Serialize)]
struct PcieLink {
    speed_gt_s: f64,
    width: u32,
}

#[derive(Serialize)]
struct Controller<'a> {
    id: Option<&'a str>,
    name: Option<&'a str>,
    pci_id: Option<&'a str>,
    vendor: Option<&'a str>,
    product: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pcie_link: Option<PcieLink>,
    root_hubs: Vec<String>,
    #[serde(skip_serializing_if = "<[(&str, &str)]>::is_empty")]
    port_pairs: &'a [(&'a str, &'a str)],
}

#[derive(Serialize)]
struct RootHub<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    empty_ports: Option<&'a [u8]>,
    empty: bool,
    path: &'a str,
    bus: Option<u32>,
    controller: Option<&'a str>,
    device: Option<&'a Device>,
}

#[derive(Serialize)]
struct Port<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    empty_ports: Option<&'a [u8]>,
    path: &'a str,
    root_hub: &'a str,
    parent: &'a str,
    number: Option<u32>,
    device: Option<&'a Device>,
    link: Option<crate::report::LinkRow<'a>>,
}

fn controllers(usb: &Snapshot) -> Vec<Group<'_>> {
    let mut buses = BTreeMap::<_, Bus<'_>>::new();
    for d in usb.devices.values() {
        if let Some(bus) = d.path.strip_prefix("usb") {
            buses.entry(bus).or_default().root = Some(d);
        } else if let Some((bus, _)) = d.path.split_once('-') {
            let ports = &mut buses.entry(bus).or_default().ports;
            let mut path = d.path.as_str();
            // Retain a missing parent as an explicit gap in a hotplug snapshot.
            while ports.insert(path) {
                let Some((parent, _)) = path.rsplit_once('.') else { break };
                path = parent;
            }
        }
    }
    let mut buses: Vec<_> = buses.into_iter().collect();
    buses.sort_by_key(|(bus, _)| bus.parse::<u32>().ok());
    let mut groups = Vec::<Group<'_>>::new();
    for (number, bus) in buses {
        let id = bus.root.and_then(|d| d.controller.as_deref());
        if let Some(group) = id.and_then(|id| groups.iter_mut().find(|g| g.id == Some(id))) {
            group.buses.push((number, bus));
        } else {
            groups.push(Group {
                id,
                buses: vec![(number, bus)],
            });
        }
    }
    groups
}

fn speed(d: &Device) -> String {
    match d.speed_mbps {
        Some(n) if n >= 1000.0 => format!("{}G", n / 1000.0),
        Some(n) => format!("{n}M"),
        None => "?M".to_owned(),
    }
}

fn percent(us_per_ms: f64) -> String {
    let pct = us_per_ms / 10.0;
    if pct > 0.0 && pct < 0.005 { "<0.01%".into() } else { format!("{pct:.2}%") }
}

#[derive(Default)]
struct Demand {
    modeled: f64,
    payload: f64,
    unknown: bool,
    endpoints: usize,
}

impl Demand {
    fn render(&self, min_pct: f64, opt: Options) -> Option<String> {
        let total = self.modeled + self.payload;
        // Compare the directional sum before rounding or splitting its components.
        if !self.unknown && (total == 0.0 || total / 10.0 < min_pct) {
            return None;
        }
        let mut items = Vec::new();
        if opt.breakdown {
            if self.modeled > 0.0 {
                items.push(format!("{} modeled", percent(self.modeled)));
            }
            if self.payload > 0.0 {
                items.push(format!("{} payload", percent(self.payload)));
            }
        } else if total > 0.0 {
            items.push(percent(total));
        }
        if self.unknown {
            items.push("?".into());
        }
        let mut text = match items.len() {
            0 => return None,
            1 => items.pop().unwrap(),
            _ => format!("({})", items.join(" + ")),
        };
        if opt.count {
            text.push_str(&format!(" {}", self.endpoints));
        }
        Some(text)
    }
}

fn link_demand(link: &Link, opt: Options) -> String {
    let mut periodic: [[Demand; 2]; 2] = Default::default();
    for c in &link.contributors {
        let k = match c.kind {
            Kind::Isochronous => 0,
            Kind::Interrupt => 1,
            Kind::Bulk => continue,
        };
        let d = &mut periodic[k][usize::from(c.address & 0x80 == 0)];
        d.endpoints += 1;
        match c.basis {
            Basis::Modeled => d.modeled += c.us,
            Basis::PayloadOnly => d.payload += c.us,
            Basis::Unknown => d.unknown = true,
        }
    }
    let mut bulk = [0usize; 2];
    for ep in &link.bulk_endpoints {
        bulk[usize::from(ep.address & 0x80 == 0)] += 1;
    }
    let mut groups = Vec::new();
    for (i, name) in ["ISO", "INT", "BULK"].into_iter().enumerate() {
        let dirs = ["in", "out"]
            .into_iter()
            .enumerate()
            .filter_map(|(dir, label)| {
                let value = if i < 2 {
                    periodic[i][dir].render(opt.threshold_pct[i], opt)
                } else {
                    (bulk[dir] > 0).then(|| bulk[dir].to_string())
                };
                value.map(|v| format!("{v} {label}"))
            })
            .collect::<Vec<_>>();
        if !dirs.is_empty() {
            groups.push(format!("{name} {}", dirs.join(" / ")));
        }
    }
    groups.join(" · ")
}

const fn branch(last: bool) -> &'static str {
    if last { "└─ " } else { "├─ " }
}
const fn continuation(last: bool) -> &'static str {
    if last { "   " } else { "│  " }
}

fn parent_port(path: &str) -> Option<&str> {
    path.rsplit_once('.').map(|(parent, _)| parent)
}

fn path_key(path: &str) -> Vec<Option<u32>> {
    path.split(['-', '.']).map(|n| n.parse().ok()).collect()
}

fn port_pairs<'a>(usb: &'a Snapshot, group: &Group<'_>, opt: Options) -> Vec<(&'a str, &'a str)> {
    let visible = |path: &str| {
        group.buses.iter().any(|(bus, nodes)| {
            if opt.hide_empty || opt.only.is_some() {
                nodes.ports.contains(path)
            } else {
                path.split_once('-').is_some_and(|(b, _)| b == *bus)
            }
        })
    };
    let mut pairs: Vec<_> = usb
        .port_peers
        .iter()
        .filter(|(a, b)| path_key(a) < path_key(b) && (visible(a) || visible(b)))
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    pairs.sort_by_cached_key(|(a, _)| path_key(a));
    pairs
}

/// Use the observed paths (including missing ancestors inferred from descendants)
/// so a gap during hotplug never makes an occupied port look vacant.
fn empty_ports(hub: Option<&Device>, prefix: &str, observed: &BTreeSet<&str>, opt: Options) -> Option<Vec<u8>> {
    if opt.hide_empty || opt.only.is_some() {
        return None;
    }
    let n = hub?.max_ports.filter(|n| *n > 0)?;
    Some((1..=n).filter(|p| !observed.contains(format!("{prefix}{p}").as_str())).collect())
}

fn empty_label(ports: Option<&[u8]>) -> String {
    match ports {
        Some([first, rest @ ..]) => {
            let mut numbers = first.to_string();
            for p in rest {
                numbers.push_str(&format!(",{p}"));
            }
            format!("  [empty ports: {numbers}]")
        }
        _ => String::new(),
    }
}

/// The total number of root ports Linux reports (maxchild), shown for every
/// observed root regardless of filters, with the controller that backs the
/// bus — so sibling roots naming one controller are visibly one host.
fn root_ports_label(root: Option<&Device>, controller: Option<&str>) -> String {
    let Some(n) = root.and_then(|d| d.max_ports).filter(|n| *n > 0) else {
        return String::new();
    };
    let ports = if n == 1 { "1 root port".to_owned() } else { format!("{n} root ports") };
    match controller.map(Path::new).and_then(|path| path.file_name()).and_then(|name| name.to_str()) {
        Some(name) => format!("  [{ports} on {}]", literal(name)),
        None => format!("  [{ports}; controller unknown]"),
    }
}

fn pcm_modes(streams: &[Stream]) -> BTreeMap<&str, String> {
    let mut by_path = BTreeMap::<_, BTreeSet<_>>::new();
    for s in streams.iter().filter(|s| s.rate_hz > 0) {
        let direction = if s.direction == "playback" { "out" } else { "in" };
        let depth = format_bit_depth(&s.format);
        let float = depth.is_some() && s.format.starts_with("FLOAT");
        by_path.entry(s.path.as_str()).or_default().insert((direction, s.rate_hz, depth, float));
    }
    by_path
        .into_iter()
        .map(|(path, modes)| {
            let labels: Vec<_> = modes
                .into_iter()
                .map(|(direction, hz, depth, float)| {
                    let bits = depth.map_or_else(|| "?b".to_owned(), |bits| format!("{bits}{}", if float { "f" } else { "b" }));
                    format!("{}kHz/{bits} {direction}", f64::from(hz) / 1000.0)
                })
                .collect();
            (path, format!("  [PCM {}]", labels.join(" · ")))
        })
        .collect()
}

pub fn show(
    out: &mut Output<'_>,
    usb: &Snapshot,
    links: &[Link],
    streams: &[Stream],
    badges: Option<&Badges>,
    opt: Options,
    pci: &BTreeMap<String, isols_linux::pci::PciController>,
) -> io::Result<()> {
    let mut groups = controllers(usb);
    if opt.hide_empty {
        for group in &mut groups {
            group.buses.retain(|(_, bus)| !bus.ports.is_empty());
        }
        groups.retain(|g| !g.buses.is_empty());
    } else if opt.only.is_none() {
        for id in pci.keys() {
            if !groups.iter().any(|g| g.id == Some(id)) {
                groups.push(Group {
                    id: Some(id),
                    buses: Vec::new(),
                });
            }
        }
    }
    if groups.is_empty() {
        return out.heading(if opt.only.is_some() {
            "No matching endpoints or incomplete devices found."
        } else {
            "No attached USB devices found."
        });
    }
    let links: BTreeMap<_, _> = links.iter().map(|l| (l.path.as_str(), l)).collect();
    let modes = pcm_modes(streams);
    for group in groups {
        let pairs = port_pairs(usb, &group, opt);
        let name = group.id.and_then(|id| Path::new(id).file_name()?.to_str());
        let root_hubs = group.buses.iter().map(|(bus, _)| format!("usb{bus}")).collect();
        let info = group.id.and_then(|id| pci.get(id));
        let vendor = info.and_then(|i| i.vendor.as_deref());
        let product = info.and_then(|i| i.product.as_deref());
        let pci_id = info.map(|i| i.pci_id.as_str());
        let pcie = info.and_then(|i| i.pcie_link).map(|link| PcieLink { speed_gt_s: link.speed_gt_s, width: link.width });
        let pcie_label =
            pcie.as_ref().map(|link| format!("  [reported PCIe link: {} GT/s ×{}]", link.speed_gt_s, link.width));
        out.row(
            "controller",
            Controller {
                id: group.id,
                name,
                pci_id,
                vendor,
                product,
                pcie_link: pcie,
                root_hubs,
                port_pairs: &pairs,
            },
            || {
                let mut line = format!("Controller {}", literal(name.unwrap_or("unknown")));
                if let Some(label) = product.or(pci_id) {
                    line.push_str("  ");
                    if let Some(vendor) = vendor {
                        // pci.ids often gives a recognizable trade name in brackets.
                        let short = vendor
                            .strip_suffix(']')
                            .and_then(|s| s.rsplit_once(" ["))
                            .map(|(_, alias)| alias)
                            .unwrap_or(vendor);
                        line.push_str(&literal(short));
                        line.push(' ');
                    }
                    line.push_str(&literal(label));
                }
                if group.buses.is_empty() {
                    line.push_str("  [no root hubs]");
                }
                if let Some(label) = &pcie_label {
                    // "reported": Linux's sysfs view of the uplink, not a
                    // verified physical property or a bottleneck claim.
                    line.push_str(label);
                }
                if !pairs.is_empty() {
                    line.push_str("\n   Port pairs (kernel): ");
                    line.push_str(&pairs.iter().map(|(a, b)| format!("{a} ↔ {b}")).collect::<Vec<_>>().join(" · "));
                }
                line
            },
        )?;
        let nbus = group.buses.len();
        for (i, (bus, nodes)) in group.buses.into_iter().enumerate() {
            let last_bus = i + 1 == nbus;
            let root = format!("usb{bus}");
            let vacant = empty_ports(nodes.root, &format!("{bus}-"), &nodes.ports, opt);
            out.row(
                "root_hub",
                RootHub {
                    empty_ports: vacant.as_deref(),
                    empty: nodes.ports.is_empty(),
                    path: &root,
                    bus: bus.parse().ok(),
                    controller: group.id,
                    device: nodes.root,
                },
                || {
                    format!(
                        "{}{root}  {}{}{}{}",
                        branch(last_bus),
                        nodes.root.map_or_else(|| "[not observed]".into(), speed),
                        if nodes.ports.is_empty() && vacant.is_none() { "  [empty]" } else { "" },
                        empty_label(vacant.as_deref()),
                        root_ports_label(nodes.root, group.id),
                    )
                },
            )?;
            let mut ports: Vec<_> = nodes.ports.iter().copied().collect();
            ports.sort_by_cached_key(|p| path_key(p));
            let mut last_child = BTreeMap::new();
            let mut gaps_below = BTreeSet::new();
            for &path in &ports {
                last_child.insert(parent_port(path).unwrap_or(&root), path);
                if !usb.devices.contains_key(path) {
                    let mut gap = path;
                    while let Some(par) = parent_port(gap) {
                        gaps_below.insert(par);
                        gap = par;
                    }
                }
            }
            // Numeric preorder, with one continuation stroke per non-last ancestor.
            let mut ancestors = Vec::new();
            for path in ports {
                let par = parent_port(path).unwrap_or(&root);
                let last = last_child[par] == path;
                ancestors.truncate(path.matches('.').count());
                let device = usb.devices.get(path);
                let vacant = empty_ports(device, &format!("{path}."), &nodes.ports, opt);
                let link = links.get(path).copied();
                let port = Port {
                    empty_ports: vacant.as_deref(),
                    path,
                    root_hub: &root,
                    parent: par,
                    number: path.rsplit(['.', '-']).next().and_then(|n| n.parse().ok()),
                    device,
                    link: link.map(crate::report::link_row),
                };
                out.row("port", port, || {
                    let mut line = String::from(continuation(last_bus));
                    for &a in &ancestors {
                        line.push_str(continuation(a));
                    }
                    line.push_str(branch(last));
                    line.push_str(path);
                    if let Some(d) = device {
                        line.push_str(&format!("  {}  {}", literal(d.product.as_deref().unwrap_or("(unnamed)")), speed(d)));
                        if let Some(mode) = modes.get(path) {
                            line.push_str(mode);
                        }
                    } else {
                        line.push_str(" [not observed]");
                    }
                    if let Some(tag) = badges.and_then(|b| b.badge(path)) {
                        line.push_str("  ");
                        line.push_str(tag);
                    }
                    line.push_str(&empty_label(vacant.as_deref()));
                    if let Some(l) = link {
                        let demand = link_demand(l, opt);
                        if !demand.is_empty() {
                            line.push_str(if l.is_hub { "  uplink: " } else { "  " });
                            line.push_str(&demand);
                        }
                    }
                    if gaps_below.contains(path) || link.is_none_or(|l| !l.complete || l.includes_incomplete) {
                        line.push_str("  [incomplete]");
                    }
                    line
                })?;
                ancestors.push(last);
            }
        }
    }
    Ok(())
}
