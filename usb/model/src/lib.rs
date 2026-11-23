//! A snapshot of selected USB settings. `None` means unavailable, not zero.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Linux topology identifiers (e.g. `usb1`, `1-3`, `1-1.4`), not USB addresses.
    pub devices: BTreeMap<String, Device>,
    /// Logical port paths paired by the kernel, including vacant ports. Both directions are recorded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub port_peers: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub path: String,
    pub product: Option<String>,
    /// Stable grouping key within this snapshot: canonical sysfs controller directory on Linux.
    pub controller: Option<String>,
    pub speed_mbps: Option<f64>,
    pub max_ports: Option<u8>,
    pub tt: Option<TtMode>,
    pub endpoints: Vec<Endpoint>,
    /// False if the source could not account for all selected periodic demand.
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtMode {
    Single,
    Multi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Isochronous,
    Interrupt,
    Bulk,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    pub configuration: u8,
    pub interface: u8,
    pub alternate: u8,
    pub address: u8,
    pub kind: Kind,
    /// Maximum periodic payload across all transactions in one service opportunity. Not applicable to bulk.
    pub bytes: Option<u32>,
    /// Periodic service interval. Not applicable to bulk.
    pub interval_us: Option<u32>,
    /// Maximum payload per packet. Zero means an unavailable max packet size for bulk.
    pub packet_bytes: u16,
    /// Periodic transactions per service opportunity. Not applicable (zero) for bulk.
    pub transactions: u8,
}

impl Endpoint {
    /// Maximum payload per packet, if available. Only periodic endpoints can advertise zero.
    pub fn max_packet_bytes(&self) -> Option<u16> {
        (self.kind != Kind::Bulk || self.packet_bytes != 0).then_some(self.packet_bytes)
    }

    /// `"IN"` or `"OUT"` as encoded in bit 7 of the endpoint address.
    pub fn direction(&self) -> &'static str {
        if self.address & 0x80 == 0 { "OUT" } else { "IN" }
    }
}
