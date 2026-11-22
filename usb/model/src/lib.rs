//! A snapshot of selected USB settings. `None` means unavailable, not zero.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Linux topology identifiers (e.g. `usb1`, `1-3`, `1-1.4`), not USB addresses.
    pub devices: BTreeMap<String, Device>,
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
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    pub configuration: u8,
    pub interface: u8,
    pub alternate: u8,
    pub address: u8,
    pub kind: Kind,
    /// Maximum payload across all transactions in one service opportunity.
    pub bytes: Option<u32>,
    pub interval_us: Option<u32>,
    pub packet_bytes: u16,
    pub transactions: u8,
}

impl Endpoint {
    pub fn direction(&self) -> &'static str {
        if self.address & 0x80 == 0 { "OUT" } else { "IN" }
    }
}
