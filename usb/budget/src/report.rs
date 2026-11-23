//! Attribution of periodic demand and bulk inventory onto physical links.
//!
//! For each periodic endpoint, walk the links from the device's own segment up
//! through each ancestor hub's uplink and charge each one according to what
//! the traffic looks like on *that* segment:
//!
//! * same speed as the device, with a Linux wire-time model — modeled time
//!   ([`Basis::Modeled`]);
//! * a faster segment — split transactions over a high-speed hub uplink, a
//!   low-speed device repeating over a full-speed segment, or a SuperSpeed
//!   link — payload lower bound only, reservation unknown
//!   ([`Basis::PayloadOnly`]);
//! * missing payload, interval, or speed — counted, not guessed
//!   ([`Basis::Unknown`]). A missing payload is never replaced by the base
//!   packet size: the snapshot reports `bytes: None` precisely when the
//!   selected commitment is unknown;
//! * known zero payload (an active zero-bandwidth alternate) — exactly zero
//!   everywhere: no overhead, no unknown.
//!
//! Bulk endpoints follow the same route but only appear in link inventory:
//! their per-packet payload bound is not part of link or TT demand.
//!
//! Root hubs (`usbN`) are logical topology nodes, not physical links: they
//! get no [`crate::types::Link`], traffic on independent root ports is
//! never summed, and root-hub status endpoints are never charged. The
//! snapshot preserves the tree nodes themselves.
//!
//! Full/low-speed devices are additionally charged to the transaction
//! translator at the first *high-speed* (480 Mb/s) hub on their path — the
//! only hubs with external TTs. Full-speed hubs pass the charge through to
//! the high-speed boundary port (a nested full-speed hub's whole subtree
//! shares that port's translator), and SuperSpeed hubs have none.

use std::collections::{BTreeMap, BTreeSet};

use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};

use crate::model::{self, ModeledSpeed, SPEED_EPS};
use crate::topology;
use crate::types::{Basis, BulkEndpointOnLink, Contributor, HubTt, Link, Translator, TtKey, TtReport};

/// Build the ranked link list for a snapshot.
///
/// Ranked by total periodic time (modeled plus payload lower bounds,
/// averaged per 1 ms frame), descending; then by unknown count; then by
/// path. Every non-root device in the snapshot gets a link, including idle
/// ones, so tree views and move targets remain visible.
pub fn build(s: &Snapshot) -> Vec<Link> {
    let mut accs: BTreeMap<String, Acc> = s
        .devices
        .iter()
        // Root hubs are logical nodes, not links.
        .filter(|(path, _)| !topology::is_root_path(path))
        .map(|(path, dev)| (path.clone(), Acc::new(path, dev)))
        .collect();
    inherit_controllers(&mut accs, s);

    let mut translators: BTreeMap<TtKey, TtAcc> = BTreeMap::new();
    for (path, dev) in &s.devices {
        let translator = dev
            .speed_mbps
            .filter(|&speed| model::is_full_or_low(speed))
            .and_then(|speed| resolve_translator(s, path, speed));
        if let Some(key) = &translator {
            accs.get_mut(path).expect("accumulator exists").translator = Some(key.clone());
        }
        for ep in &dev.endpoints {
            match ep.kind {
                Kind::Bulk => route_bulk(&mut accs, path, ep),
                Kind::Isochronous | Kind::Interrupt => attribute(s, &mut accs, &mut translators, path, dev, ep, translator.as_ref()),
            }
        }
    }
    // An incomplete descriptor account taints every physical ancestor even
    // when the device yielded no known endpoints at all.
    for (path, dev) in &s.devices {
        if dev.complete {
            continue;
        }
        let mut cur = Some(path.clone());
        while let Some(segment) = cur {
            if let Some(ac) = accs.get_mut(&segment) {
                ac.includes_incomplete = true;
            }
            cur = topology::parent_path(&segment);
        }
    }
    attach_tt_reports(&mut accs, &translators, s);

    let mut links: Vec<Link> = accs.into_values().map(Acc::into_link).collect();
    links.sort_by(|a, b| {
        b.total_periodic_us()
            .partial_cmp(&a.total_periodic_us())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.unknown_total().cmp(&a.unknown_total()))
            .then_with(|| a.path.cmp(&b.path))
    });
    links
}

/// Per-link accumulator; becomes a [`Link`].
struct Acc {
    path: String,
    parent: Option<String>,
    controller: Option<String>,
    depth: usize,
    product: Option<String>,
    speed_mbps: Option<f64>,
    is_hub: bool,
    hub_tt: Option<HubTt>,
    complete: bool,
    iso_modeled_us: f64,
    int_modeled_us: f64,
    iso_payload_us: f64,
    int_payload_us: f64,
    iso_unknown: u32,
    int_unknown: u32,
    includes_incomplete: bool,
    translator: Option<TtKey>,
    tt: Option<TtReport>,
    contributors: Vec<Contributor>,
    bulk_endpoints: Vec<BulkEndpointOnLink>,
}

impl Acc {
    fn new(path: &str, dev: &Device) -> Self {
        let is_hub = dev.max_ports.is_some_and(|ports| ports > 0);
        // Only high-speed hubs carry an active external TT mode; root hubs
        // are not links, full/low-speed hubs have no TT, and SuperSpeed
        // hubs have none.
        let hub_tt = (is_hub && dev.speed_mbps.is_some_and(model::is_high_speed)).then(|| HubTt::from(dev.tt));
        Acc {
            path: path.to_string(),
            parent: topology::parent_path(path),
            controller: dev.controller.clone(),
            depth: topology::depth(path),
            product: dev.product.clone(),
            speed_mbps: dev.speed_mbps,
            is_hub,
            hub_tt,
            complete: dev.complete,
            iso_modeled_us: 0.0,
            int_modeled_us: 0.0,
            iso_payload_us: 0.0,
            int_payload_us: 0.0,
            iso_unknown: 0,
            int_unknown: 0,
            includes_incomplete: false,
            translator: None,
            tt: None,
            contributors: Vec::new(),
            bulk_endpoints: Vec::new(),
        }
    }

    fn into_link(mut self) -> Link {
        self.contributors.sort_by(|a, b| {
            b.us.partial_cmp(&a.us)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.device.cmp(&b.device))
                .then_with(|| a.address.cmp(&b.address))
        });
        self.bulk_endpoints
            .sort_by(|a, b| (a.device.as_str(), a.interface, a.alternate, a.address).cmp(&(b.device.as_str(), b.interface, b.alternate, b.address)));
        let budget = model::periodic_budget_us_per_frame(self.speed_mbps);
        let iso_lower_bound = self.iso_modeled_us + self.iso_payload_us;
        let int_lower_bound = self.int_modeled_us + self.int_payload_us;
        Link {
            path: self.path,
            parent: self.parent,
            controller: self.controller,
            depth: self.depth,
            product: self.product,
            speed_mbps: self.speed_mbps,
            is_hub: self.is_hub,
            hub_tt: self.hub_tt,
            complete: self.complete,
            iso_modeled_us: self.iso_modeled_us,
            int_modeled_us: self.int_modeled_us,
            iso_payload_us: self.iso_payload_us,
            int_payload_us: self.int_payload_us,
            iso_unknown: self.iso_unknown,
            int_unknown: self.int_unknown,
            periodic_budget_us_per_frame: budget,
            iso_pct_of_frame: iso_lower_bound / 10.0,
            int_pct_of_frame: int_lower_bound / 10.0,
            iso_pct_of_periodic: budget.map(|b| iso_lower_bound / b * 100.0),
            int_pct_of_periodic: budget.map(|b| int_lower_bound / b * 100.0),
            peak_unknown: true,
            includes_incomplete: self.includes_incomplete,
            translator: self.translator,
            tt: self.tt,
            contributors: self.contributors,
            bulk_endpoints: self.bulk_endpoints,
        }
    }
}

/// Record one bulk endpoint at each traversed link without charging demand.
fn route_bulk(accs: &mut BTreeMap<String, Acc>, path: &str, ep: &Endpoint) {
    let packet_bytes = ep.max_packet_bytes();
    let mut cur = path.to_string();
    while let Some(ac) = accs.get_mut(&cur) {
        let speed = ac.speed_mbps.filter(|&speed| speed.is_finite() && speed > 0.0);
        let payload_us_per_max_packet = packet_bytes
            .zip(speed)
            .map(|(bytes, speed)| model::payload_us(u32::from(bytes), speed))
            .filter(|us| us.is_finite());
        ac.bulk_endpoints.push(BulkEndpointOnLink {
            device: path.to_string(),
            interface: ep.interface,
            alternate: ep.alternate,
            address: ep.address,
            direction: ep.direction().to_string(),
            packet_bytes,
            payload_us_per_max_packet,
        });

        let Some(parent) = ac.parent.clone() else { break };
        cur = parent;
    }
}

/// Per-translator accumulator.
#[derive(Default)]
struct TtAcc {
    iso_us: f64,
    int_us: f64,
    iso_unknown: u32,
    int_unknown: u32,
    devices: BTreeSet<String>,
}

/// Endpoint facts independent of the link being charged.
struct EpFacts {
    is_input: bool,
    isoc: bool,
    payload: Option<u32>,
    transactions: u32,
    packet_bytes: u16,
    interval: Option<u32>,
}

impl EpFacts {
    fn of(ep: &Endpoint, dev_speed: Option<f64>) -> Self {
        let is_input = ep.address & 0x80 != 0;
        let isoc = matches!(ep.kind, Kind::Isochronous);
        let high_speed = dev_speed.is_some_and(model::is_high_speed);
        let transactions = if high_speed && ep.transactions > 0 { u32::from(ep.transactions) } else { 1 };
        EpFacts {
            is_input,
            isoc,
            payload: ep.bytes,
            transactions,
            packet_bytes: ep.packet_bytes,
            interval: ep.interval_us,
        }
    }

    /// Payload of a single transaction, not below the base packet size.
    fn per_transaction_bytes(&self, payload: u32) -> u64 {
        let per = payload / self.transactions;
        u64::from(per.max(u32::from(self.packet_bytes)))
    }
}

/// Charge one endpoint to every physical link it traverses, and to its
/// translator. Root hubs have no link, so walks naturally stop there.
#[allow(clippy::too_many_arguments)]
fn attribute(
    s: &Snapshot,
    accs: &mut BTreeMap<String, Acc>,
    translators: &mut BTreeMap<TtKey, TtAcc>,
    path: &str,
    dev: &Device,
    ep: &Endpoint,
    translator: Option<&TtKey>,
) {
    let facts = EpFacts::of(ep, dev.speed_mbps);
    let is_isoc = matches!(ep.kind, Kind::Isochronous);
    let mut own_edge = true;
    let mut cur = path.to_string();
    while let Some(ac) = accs.get_mut(&cur) {
        let edge_speed = s.devices.get(&cur).and_then(|d| d.speed_mbps);
        let (basis, us, note) = edge_contribution(&facts, dev.speed_mbps, edge_speed);

        match (is_isoc, basis) {
            (true, Basis::Modeled) => ac.iso_modeled_us += us,
            (false, Basis::Modeled) => ac.int_modeled_us += us,
            (true, Basis::PayloadOnly) => ac.iso_payload_us += us,
            (false, Basis::PayloadOnly) => ac.int_payload_us += us,
            (true, Basis::Unknown) => ac.iso_unknown += 1,
            (false, Basis::Unknown) => ac.int_unknown += 1,
        }
        ac.contributors.push(Contributor {
            device: path.to_string(),
            product: dev.product.clone(),
            interface: ep.interface,
            alternate: ep.alternate,
            address: ep.address,
            direction: ep.direction().to_string(),
            kind: ep.kind,
            bytes: ep.bytes,
            interval_us: ep.interval_us,
            transactions: facts.transactions,
            us,
            basis,
            note,
        });

        if own_edge {
            // The device's own segment runs at the device's speed, so its
            // modeled time here is what the translator performs downstream.
            if let Some(key) = translator {
                let entry = translators.entry(key.clone()).or_default();
                match (is_isoc, basis) {
                    (true, Basis::Modeled) => entry.iso_us += us,
                    (false, Basis::Modeled) => entry.int_us += us,
                    (true, Basis::Unknown) => entry.iso_unknown += 1,
                    (false, Basis::Unknown) => entry.int_unknown += 1,
                    (_, Basis::PayloadOnly) => {}
                }
                entry.devices.insert(path.to_string());
            }
            own_edge = false;
        }

        let Some(parent) = topology::parent_path(&cur) else { break };
        cur = parent;
    }
}

/// Time for one endpoint crossing one link, as average µs per 1 ms frame.
fn edge_contribution(facts: &EpFacts, dev_speed: Option<f64>, edge_speed: Option<f64>) -> (Basis, f64, Option<String>) {
    let Some(payload) = facts.payload else {
        // The snapshot reports None when the selected commitment is
        // unknown (unreadable descriptors, unparsable mult or companion).
        // The base packet size is not a commitment; never substitute it.
        return (Basis::Unknown, 0.0, Some("payload unavailable".to_string()));
    };
    // A selected zero-bandwidth alternate is known to reserve nothing:
    // neither transaction overhead nor an unknown placeholder.
    if payload == 0 {
        return (Basis::Modeled, 0.0, Some("zero-bandwidth setting: no periodic reservation".to_string()));
    }
    let Some(interval) = facts.interval.filter(|i| *i > 0) else {
        return (Basis::Unknown, 0.0, Some("service interval unavailable".to_string()));
    };
    let per_frame = |us_per_interval: f64| us_per_interval * 1_000.0 / f64::from(interval);

    match (dev_speed, edge_speed) {
        (Some(ds), Some(es)) if (es - ds).abs() < SPEED_EPS => match model::modeled_speed(es) {
            Some(ModeledSpeed::Low) if facts.isoc => (Basis::Unknown, 0.0, Some("low-speed isochronous is unsupported".to_string())),
            Some(speed) => {
                let ns = match speed {
                    ModeledSpeed::Low => model::low_speed_interrupt_ns(facts.is_input, u64::from(payload)),
                    ModeledSpeed::Full => model::full_speed_ns(facts.is_input, facts.isoc, u64::from(payload)),
                    ModeledSpeed::High => u64::from(facts.transactions) * model::high_speed_ns(facts.isoc, facts.per_transaction_bytes(payload)),
                };
                (Basis::Modeled, per_frame(ns as f64 / 1_000.0), None)
            }
            None => (
                Basis::PayloadOnly,
                per_frame(model::payload_us(payload, es)),
                Some("no wire-time model at this speed; payload lower bound only".to_string()),
            ),
        },
        // Faster segment: only the payload bound is knowable there. High
        // speed carries the traffic as split transactions; a full-speed
        // segment repeating low-speed traffic is not a split; SuperSpeed
        // has no wire-time model at all.
        (Some(ds), Some(es)) if es > ds + SPEED_EPS => {
            let note = if es >= model::SUPER_SPEED_MBPS {
                "SuperSpeed link has no wire-time model here; payload lower bound only"
            } else if model::is_high_speed(es) {
                "high-speed segment carries split transactions; reservation unknown"
            } else {
                "low-speed traffic repeats over this full-speed segment; reservation unknown"
            };
            (Basis::PayloadOnly, per_frame(model::payload_us(payload, es)), Some(note.to_string()))
        }
        (Some(_), Some(_)) => (
            Basis::Unknown,
            0.0,
            Some("segment is slower than the device; speeds would have to change".to_string()),
        ),
        _ => (Basis::Unknown, 0.0, Some("device or link speed unavailable".to_string())),
    }
}

/// Find the external transaction translator for a full/low-speed device.
///
/// Only high-speed (480 Mb/s) hubs have external TTs. Walk up through
/// full-speed hubs — a low-speed device behind one still resolves to the
/// high-speed boundary port, and a nested full-speed hub's whole subtree
/// shares that port's translator — past SuperSpeed hubs, which have none.
/// A path whose boundary would be the root hub returns `None`: the
/// controller handles full/low speed directly, with no external TT and no
/// hub uplink to charge.
fn resolve_translator(s: &Snapshot, dev_path: &str, _dev_speed: f64) -> Option<TtKey> {
    let mut below = dev_path.to_string();
    loop {
        let cur = topology::parent_path(&below)?;
        let cdev = s.devices.get(&cur)?;
        if topology::is_root_path(&cur) {
            return None;
        }
        if cdev.speed_mbps.is_some_and(model::is_high_speed) {
            let port = match cdev.tt {
                Some(TtMode::Multi) => topology::last_port(&below),
                _ => None,
            };
            return Some(TtKey { hub: cur, port });
        }
        // Segment speed unknown: do not predict translator isolation.
        cdev.speed_mbps?;
        below = cur;
    }
}

/// Attach translator reports to the boundary hubs' links.
fn attach_tt_reports(accs: &mut BTreeMap<String, Acc>, translators: &BTreeMap<TtKey, TtAcc>, s: &Snapshot) {
    let mut reports: BTreeMap<String, TtReport> = BTreeMap::new();
    for (key, acc) in translators {
        let mode = s.devices.get(&key.hub).map(|d| HubTt::from(d.tt)).unwrap_or(HubTt::Unknown);
        let report = reports.entry(key.hub.clone()).or_insert_with(|| TtReport {
            hub: key.hub.clone(),
            mode,
            translators: Vec::new(),
        });
        report.translators.push(Translator {
            port: key.port,
            iso_us: acc.iso_us,
            int_us: acc.int_us,
            iso_unknown: acc.iso_unknown,
            int_unknown: acc.int_unknown,
            devices: acc.devices.iter().cloned().collect(),
        });
    }
    for report in reports.values_mut() {
        // Option<u8> ordering places the shared (portless) translator first.
        report.translators.sort_by_key(|t| t.port);
    }
    for (hub, report) in reports {
        if let Some(ac) = accs.get_mut(&hub) {
            ac.tt = Some(report);
        }
    }
}

/// Fill missing controller names from the nearest ancestor (root hubs keep
/// them in the snapshot even though they are not links).
fn inherit_controllers(accs: &mut BTreeMap<String, Acc>, s: &Snapshot) {
    let paths: Vec<String> = accs.keys().cloned().collect();
    for path in paths {
        if accs.get(&path).is_some_and(|ac| ac.controller.is_some()) {
            continue;
        }
        let mut found = None;
        let mut cur = topology::parent_path(&path);
        while let Some(ancestor) = cur {
            if let Some(controller) = s.devices.get(&ancestor).and_then(|d| d.controller.clone()) {
                found = Some(controller);
                break;
            }
            cur = topology::parent_path(&ancestor);
        }
        if let Some(ac) = accs.get_mut(&path) {
            ac.controller = found;
        }
    }
}
