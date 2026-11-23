//! Attribute periodic USB demand to the links and transaction translators
//! that carry it.
//!
//! A snapshot from `isols-usb` names devices by sysfs path with their
//! selected endpoint settings. This library turns that into ranked,
//! per-link time budgets and answers "what if this device moved?" purely.
//!
//! # What the numbers are
//!
//! * Periodic times are **averages in microseconds per 1 ms frame**: each
//!   transaction's modeled time divided by its own service interval, so
//!   endpoints with different intervals can be summed honestly.
//! * Full and low speed use Linux's `usb_calc_bus_time` estimates
//!   (`drivers/usb/core/hcd.c`); high speed uses its `HS_NSECS` ceilings
//!   with per-microframe transaction counts. A 582 B full-speed ISO OUT
//!   endpoint every 1 ms models to 461.313 µs — 46% of a frame, 51.3% of
//!   the 900 µs periodic allowance.
//! * Where no reservation model exists — split transactions over a
//!   high-speed hub uplink, low-speed traffic repeating over a full-speed
//!   segment, SuperSpeed links — the payload lower bound
//!   `bytes × 8 / speed` is shown and the reservation labeled unknown.
//!   The 9.7 µs in the README's move example is exactly that bound.
//! * A missing payload is unknown demand, never the base packet size
//!   standing in for a commitment; it is counted, not displayed as zero.
//! * A known zero payload (an active zero-bandwidth alternate setting)
//!   contributes exactly zero everywhere: no transaction overhead, no
//!   unknown entry.
//! * Bulk endpoints are listed on the links they traverse, with a payload
//!   time lower bound for one maximum-sized packet where knowable. They make
//!   no periodic commitment and reveal neither actual traffic nor throughput.
//! * Peak frame occupancy and admission headroom are **unknown**: sysfs
//!   exposes no schedule placement, so every [`types::Link`] carries
//!   `peak_unknown`. Modest averages can hide a microframe that cannot
//!   fit; a bandwidth refusal (`-ENOSPC`) in the kernel log is stronger
//!   evidence than any percentage here.
//!
//! # Topology rules
//!
//! Each device contributes to every physical link it traverses — its own
//! segment and each ancestor hub's uplink — charged as that segment sees
//! the traffic. Root hubs (`usbN`) are logical topology nodes preserved by
//! the snapshot, not links: independent root ports are never summed, and
//! root-hub status endpoints are never charged. A full/low-speed device
//! whose speed boundary is the root hub itself reaches the controller
//! directly: no external TT and no hub uplink to charge.
//!
//! External transaction translators live only in high-speed (480 Mb/s)
//! hubs. Full/low-speed devices behind one are charged to the translator
//! at the speed boundary: per-port for multi-TT hubs — a nested full-speed
//! hub's whole subtree shares the boundary port's translator, and a
//! low-speed device behind a full-speed hub still resolves there — hub-wide
//! for single-TT, and conservatively shared when the active mode is
//! unknown. SuperSpeed hubs have no TT.

#![deny(missing_docs)]

pub mod hypothetical;
pub mod model;
pub mod report;
pub mod topology;
pub mod types;

use isols_usb::Snapshot;

pub use types::{Basis, BulkEndpointOnLink, Contributor, HubTt, Link, Translator, TtKey, TtReport};

/// Rank every physical link in the snapshot by the periodic time it
/// carries.
///
/// One [`Link`] per non-root device, keyed by that device's path. Root
/// hubs stay logical topology nodes in the snapshot: they produce no link,
/// so traffic on independent root ports is never summed and root-hub
/// status endpoints are never charged. Links are ordered by total periodic
/// time (modeled plus payload lower bounds) descending, then by unknown
/// endpoint count, then by path. Devices with nothing periodic still
/// appear, so trees and move targets stay visible.
pub fn links(s: &Snapshot) -> Vec<Link> {
    report::build(s)
}

/// Re-key the leaf device at `from` to vacant port path `to` in a cloned
/// snapshot, keeping its device settings unchanged.
///
/// See [`hypothetical::move_leaf`] for the validation rules; the returned
/// snapshot appends a warning naming the hypothesis. The input snapshot is
/// never modified.
pub fn moved(s: &Snapshot, from: &str, to: &str) -> Result<Snapshot, String> {
    hypothetical::move_leaf(s, from, to)
}
