use crate::output::{Output, literal};
use isols_budget::topology::parse_port_path;
use isols_usb::Snapshot;
use serde::Serialize;
use std::{io, path::Path};

#[derive(Serialize)]
struct Port<'a> {
    path: &'a str,
    root_hub: String,
    controller: Option<&'a str>,
    occupied: bool,
    product: Option<&'a str>,
    peer: Option<&'a str>,
    peer_occupied: Option<bool>,
    observed_ceiling_mbps: Option<f64>,
}

#[derive(Serialize)]
struct Link {
    path: String,
    speed_mbps: Option<f64>,
}

struct Route<'a> {
    port: Port<'a>,
    links: Vec<Link>,
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn route<'a>(s: &'a Snapshot, path: &'a str) -> io::Result<Route<'a>> {
    let (bus, chain) =
        parse_port_path(path).ok_or_else(|| invalid(format!("{} is not a USB port path; use paths from isols tree", literal(path))))?;
    let ports = chain.iter().map(u8::to_string).collect::<Vec<_>>().join(".");
    if chain.contains(&0) || format!("{bus}-{ports}") != path {
        return Err(invalid(format!(
            "{} is not a canonical USB port path; use paths from isols tree",
            literal(path)
        )));
    }
    let root_hub = format!("usb{bus}");
    let missing = |ancestor: &str| invalid(format!("cannot verify route to {path}: {ancestor} is missing from the snapshot"));
    let root = s.devices.get(&root_hub).ok_or_else(|| missing(&root_hub))?;
    let mut parent = root;
    let mut links = Vec::new();
    let mut next = bus.to_string();
    for (i, port) in chain.iter().enumerate() {
        next.push(if i == 0 { '-' } else { '.' });
        next.push_str(&port.to_string());
        if let Some(max) = parent.max_ports
            && *port > max
        {
            return Err(invalid(format!("port {port} on {} is out of range ({} ports)", parent.path, max)));
        }
        match s.devices.get(&next) {
            Some(device) => {
                links.push(Link {
                    path: next.clone(),
                    speed_mbps: device.speed_mbps,
                });
                parent = device;
            }
            None if i + 1 == chain.len() && parent.max_ports.is_some() => {
                if s.devices.keys().any(|p| p.strip_prefix(path).is_some_and(|tail| tail.starts_with('.'))) {
                    return Err(missing(path));
                }
            }
            None => return Err(missing(&next)),
        }
    }
    let device = s.devices.get(path);
    let peer = s.port_peers.get(path).map(String::as_str);
    Ok(Route {
        port: Port {
            path,
            root_hub,
            controller: root.controller.as_deref(),
            occupied: device.is_some(),
            product: device.and_then(|d| d.product.as_deref()),
            peer,
            peer_occupied: peer.map(|p| s.devices.contains_key(p)),
            observed_ceiling_mbps: std::iter::once(root.speed_mbps)
                .chain(links.iter().map(|l| l.speed_mbps))
                .flatten()
                .reduce(f64::min),
        },
        links,
    })
}

#[derive(Serialize)]
struct Comparison<'a> {
    reference: &'a Port<'a>,
    candidate: &'a Port<'a>,
    shared_links: Vec<&'a Link>,
    same_controller: Option<bool>,
}

fn describe(port: &Port<'_>) -> String {
    let device = if port.occupied {
        port.product.map_or_else(|| "occupied".into(), literal)
    } else {
        "vacant".into()
    };
    let controller = port
        .controller
        .and_then(|p| Path::new(p).file_name()?.to_str())
        .map_or_else(|| "unknown".into(), literal);
    let speed = port.observed_ceiling_mbps.map_or_else(|| "unknown".into(), |s| format!("{s} Mb/s"));
    let peer = port.peer.map_or_else(String::new, |p| {
        let state = if port.peer_occupied == Some(true) {
            "occupied"
        } else {
            "no device observed"
        };
        format!("; connector peer {} ({state})", literal(p))
    });
    format!(
        "{}  {device} · controller {controller} · observed link-rate ceiling {speed}{peer}",
        port.path
    )
}

pub fn show(out: &mut Output<'_>, s: &Snapshot, reference: &str, ports: &[String]) -> io::Result<()> {
    let reference = route(s, reference)?;
    let candidates = ports.iter().map(|p| route(s, p)).collect::<io::Result<Vec<_>>>()?;
    if candidates.iter().any(|r| r.port.path == reference.port.path) {
        return Err(invalid(format!("{} is already the reference port", reference.port.path)));
    }
    out.heading(&format!("Reference: {}", describe(&reference.port)))?;
    for candidate in &candidates {
        let comparison = Comparison {
            reference: &reference.port,
            candidate: &candidate.port,
            shared_links: reference
                .links
                .iter()
                .zip(&candidate.links)
                .take_while(|(a, b)| a.path == b.path)
                .map(|(a, _)| a)
                .collect(),
            same_controller: reference.port.controller.zip(candidate.port.controller).map(|(a, b)| a == b),
        };
        out.row("port_sharing", &comparison, || {
            let sharing = if comparison.shared_links.is_empty() {
                "no shared USB link".into()
            } else {
                let labels = comparison
                    .shared_links
                    .iter()
                    .map(|l| l.speed_mbps.map_or_else(|| l.path.clone(), |s| format!("{} ({s} Mb/s)", l.path)))
                    .collect::<Vec<_>>();
                format!("shared USB links: {}", labels.join(", "))
            };
            let controller = match comparison.same_controller {
                Some(true) => "same controller",
                Some(false) => "different controllers",
                None => "controller relationship unknown",
            };
            format!("  {}\n    {sharing}; {controller}", describe(&candidate.port))
        })?;
    }
    out.heading("Logical USB routes only. A vacant port has no negotiated device speed; controller headroom and bulk throughput are not measured.")
}
