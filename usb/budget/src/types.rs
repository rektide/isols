//! Public report types produced by [`crate::links`].
//!
//! Everything a UI needs to render a link, its contributors, and its
//! transaction translators is serialized here. Time figures are *averages in
//! microseconds per 1 ms frame* unless a field says otherwise; see [`crate`]
//! for what the numbers mean and what is deliberately left unknown.

use serde::Serialize;

/// How a time figure on one link was obtained.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Linux `usb_calc_bus_time` wire-time estimate for this speed
    /// (`drivers/usb/core/hcd.c`), averaged over the endpoint's interval.
    Modeled,
    /// Payload-only lower bound: `bytes × 8 / link speed`. Used where no
    /// reservation model exists — split transactions over a faster uplink,
    /// SuperSpeed links — so the scheduler's actual reservation is unknown
    /// and at least this much wire time is committed.
    PayloadOnly,
    /// No estimate: the snapshot lacked payload, interval, or speed for this
    /// endpoint on this link. Counted, never displayed as zero percent.
    Unknown,
}

/// A hub's active transaction-translator organization, as seen by Linux.
///
/// Mirrors [`isols_usb::TtMode`] plus the state where a hub exists but its
/// active mode could not be established; that state is reported rather than
/// guessed, because single- and multi-TT predict different isolation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HubTt {
    /// One translator shared by every port: devices cannot be separated by
    /// swapping ports on this hub.
    Single,
    /// One translator per downstream port: devices on different ports get
    /// independent translators and share only the uplink.
    Multi,
    /// Hub present but active mode unknown; grouping is shown as shared
    /// because isolation cannot be predicted.
    Unknown,
}

impl From<Option<isols_usb::TtMode>> for HubTt {
    fn from(mode: Option<isols_usb::TtMode>) -> Self {
        match mode {
            Some(isols_usb::TtMode::Single) => HubTt::Single,
            Some(isols_usb::TtMode::Multi) => HubTt::Multi,
            None => HubTt::Unknown,
        }
    }
}

/// Identifies one transaction translator (TT): the high-speed hub that owns
/// it plus, for multi-TT hubs, the port whose translator serves the device.
///
/// `port: None` means one translator shared across the whole hub (single-TT,
/// or mode unknown). A full-speed hub nested under a multi-TT port keeps the
/// *port's* key: its whole subtree shares that translator.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct TtKey {
    /// Path of the high-speed hub owning the translator.
    pub hub: String,
    /// Downstream port for per-port translators; `None` when shared.
    pub port: Option<u8>,
}

/// Load on one transaction translator: the full/low-speed wire time of the
/// devices it serves, averaged per 1 ms frame. The high-speed uplink
/// reservation for the splits is a separate, unknown quantity.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Translator {
    /// Port owning this translator; `None` for a hub-wide shared translator.
    pub port: Option<u8>,
    /// Average full/low-speed isochronous time served, µs per 1 ms frame.
    pub iso_us: f64,
    /// Average full/low-speed interrupt time served, µs per 1 ms frame.
    pub int_us: f64,
    /// Served isochronous endpoints with no computable estimate.
    pub iso_unknown: u32,
    /// Served interrupt endpoints with no computable estimate.
    pub int_unknown: u32,
    /// Devices routed through this translator (sysfs paths, sorted).
    pub devices: Vec<String>,
}

/// The translators of one boundary hub and their loads. Attached to the
/// link whose downstream device is that hub.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TtReport {
    /// Path of the hub owning these translators.
    pub hub: String,
    /// The hub's active mode, or [`HubTt::Unknown`].
    pub mode: HubTt,
    /// One entry per active translator: per port for multi-TT, one shared
    /// entry for single-TT. Sorted with the shared entry first.
    pub translators: Vec<Translator>,
}

/// One endpoint's demand as it crosses one link.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Contributor {
    /// Sysfs path of the device owning the endpoint.
    pub device: String,
    /// Product name, when the snapshot has one.
    pub product: Option<String>,
    /// Interface number of the selected setting.
    pub interface: u8,
    /// Selected alternate setting.
    pub alternate: u8,
    /// Endpoint address; bit 7 is the direction bit.
    pub address: u8,
    /// `"IN"` or `"OUT"`.
    pub direction: String,
    /// Transfer kind of this endpoint.
    pub kind: isols_usb::Kind,
    /// Maximum payload per service interval, if known. `Some(0)` is a known
    /// zero-bandwidth setting and contributes nothing anywhere.
    pub bytes: Option<u32>,
    /// Decoded service interval in microseconds, if known.
    pub interval_us: Option<u32>,
    /// High-speed transactions per microframe (count, 1 when not applicable).
    pub transactions: u32,
    /// Estimated average time on this link, µs per 1 ms frame. Zero for
    /// [`Basis::Unknown`] and for known zero-bandwidth endpoints.
    pub us: f64,
    /// How `us` was obtained.
    pub basis: Basis,
    /// Caveat worth showing a human, if any.
    pub note: Option<String>,
}

/// One selected bulk endpoint routed over a physical link. This is inventory,
/// not a periodic commitment or a measurement of transfers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BulkEndpointOnLink {
    /// Sysfs path of the device owning the endpoint.
    pub device: String,
    /// Interface number of the selected setting.
    pub interface: u8,
    /// Selected alternate setting.
    pub alternate: u8,
    /// Endpoint address; bit 7 is the direction bit.
    pub address: u8,
    /// `"IN"` or `"OUT"`.
    pub direction: String,
    /// Maximum payload bytes per endpoint packet, if known.
    pub packet_bytes: Option<u16>,
    /// Payload-only lower bound, in µs for one full endpoint-sized packet at
    /// this link's negotiated raw speed. Excludes protocol, line coding and
    /// scheduling costs. Not a per-interval time or throughput estimate.
    pub payload_us_per_max_packet: Option<f64>,
}

/// One physical link: the segment between a parent port and the downstream
/// device at `path`. Root hubs are logical topology nodes kept in the
/// [`isols_usb::Snapshot`], not links: no `usbN` entry exists here, traffic
/// on independent root ports is never summed into one figure, and root-hub
/// status endpoints are never charged to anything.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    /// Sysfs path of the downstream device; identifies the link.
    pub path: String,
    /// Upstream device path — a root-hub path (`usb1`) for direct
    /// root-port links. `None` can only appear for paths outside the sysfs
    /// device-path grammar.
    pub parent: Option<String>,
    /// Host controller name for this bus, when known.
    pub controller: Option<String>,
    /// Hops from the root hub (root = 0).
    pub depth: usize,
    /// Product name of the downstream device, when known.
    pub product: Option<String>,
    /// Negotiated speed of this segment (the downstream device's speed).
    pub speed_mbps: Option<f64>,
    /// Whether the downstream device is a hub.
    pub is_hub: bool,
    /// Active TT organization of the downstream hub. `None` when it is not
    /// a speed-translating hub (root hubs and full/low-speed hubs have no
    /// external TT to report).
    pub hub_tt: Option<HubTt>,
    /// Whether the downstream device's periodic demand account is complete.
    pub complete: bool,

    /// Average isochronous time from the Linux wire-time model, µs per 1 ms
    /// frame.
    pub iso_modeled_us: f64,
    /// Average interrupt time from the Linux wire-time model, µs per 1 ms
    /// frame.
    pub int_modeled_us: f64,
    /// Isychronous payload-only lower bound for traffic with no reservation
    /// model on this link (splits, SuperSpeed), µs per 1 ms frame.
    pub iso_payload_us: f64,
    /// Interrupt payload-only lower bound, µs per 1 ms frame.
    pub int_payload_us: f64,
    /// Isochronous endpoints traversing this link with no computable
    /// estimate. Never render these as zero percent.
    pub iso_unknown: u32,
    /// Interrupt endpoints traversing this link with no computable estimate.
    pub int_unknown: u32,

    /// Periodic scheduling allowance as an average per 1 ms frame: 900 µs
    /// (90% of the frame) on full/low-speed links, 800 µs (100 µs per 125 µs
    /// microframe) on high-speed links, `None` where no allowance is modeled.
    pub periodic_budget_us_per_frame: Option<f64>,
    /// `(modeled + payload) / 1000 µs × 100`, isochronous.
    pub iso_pct_of_frame: f64,
    /// `(modeled + payload) / 1000 µs × 100`, interrupt.
    pub int_pct_of_frame: f64,
    /// Share of the periodic allowance, isochronous; `None` when the
    /// allowance is unknown. A lower bound when payload-only time is present.
    pub iso_pct_of_periodic: Option<f64>,
    /// Share of the periodic allowance, interrupt; `None` likewise.
    pub int_pct_of_periodic: Option<f64>,

    /// Always true today: sysfs exposes no schedule placement, so the
    /// busiest frame or microframe and admission headroom are unknown even
    /// when averages are modeled. Averages can hide an unfittable peak.
    pub peak_unknown: bool,
    /// True when any device on this link or downstream has an incomplete
    /// periodic demand account; totals may understate demand.
    pub includes_incomplete: bool,

    /// Translator serving this link's downstream device when it runs at
    /// full/low speed behind an external high-speed hub — including the
    /// nested full-speed-hub case, which resolves to the boundary hub's
    /// port. `None` otherwise: high-speed devices translate nothing, and a
    /// full/low-speed device whose boundary is the root hub has no external
    /// TT on its path.
    pub translator: Option<TtKey>,
    /// When this link's downstream device is the boundary hub: its
    /// translators and their loads.
    pub tt: Option<TtReport>,

    /// Periodic endpoint contributions to this link, largest first.
    pub contributors: Vec<Contributor>,
    /// Selected bulk endpoints routed over this link, sorted by device,
    /// interface, alternate and address. Never included in periodic totals.
    pub bulk_endpoints: Vec<BulkEndpointOnLink>,
}

impl Link {
    /// Total periodic time attributed to this link: modeled plus
    /// payload-only lower bounds, µs per 1 ms frame. The ranking key used
    /// by [`crate::links`].
    pub fn total_periodic_us(&self) -> f64 {
        self.iso_modeled_us + self.int_modeled_us + self.iso_payload_us + self.int_payload_us
    }

    /// Periodic endpoints traversing this link with no computable estimate.
    pub fn unknown_total(&self) -> u32 {
        self.iso_unknown + self.int_unknown
    }
}
