//! Read-only snapshots of the active Linux USB sysfs topology.

pub mod pci;

use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};
use std::{cell::LazyCell, collections::BTreeMap, fs, io, path::Path};

fn text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}
fn dec<T: std::str::FromStr>(path: &Path) -> Option<T> {
    text(path)?.parse().ok()
}
fn hex(path: &Path) -> Option<u16> {
    u16::from_str_radix(&text(path)?, 16).ok()
}
fn device_name(s: &str) -> bool {
    if let Some(n) = s.strip_prefix("usb") {
        return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    }
    let Some((bus, ports)) = s.split_once('-') else {
        return false;
    };
    !bus.is_empty() && bus.bytes().all(|b| b.is_ascii_digit()) && ports.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p != "0")
}
fn interface_name(s: &str) -> Option<(String, u8, u8)> {
    let (name, suffix) = s.split_once(':')?;
    let (config, iface) = suffix.split_once('.')?;
    let owner = match name.split_once('-') {
        Some((bus, "0")) if device_name(&format!("usb{bus}")) => format!("usb{bus}"),
        Some(_) if device_name(name) => name.to_owned(),
        _ => return None,
    };
    Some((owner, config.parse().ok()?, iface.parse().ok()?))
}

/// Port objects use `usb1-port5` on a root and `1-5.2-port3` on an external hub.
fn port_path(name: &str) -> Option<String> {
    let (hub, port) = name.rsplit_once("-port")?;
    if !device_name(hub) || !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u8>().ok()? == 0 {
        return None;
    }
    Some(match hub.strip_prefix("usb") {
        Some(bus) => format!("{bus}-{port}"),
        None => format!("{hub}.{port}"),
    })
}

fn port_peer(entry: &fs::DirEntry, owner: &str) -> Option<(String, String)> {
    let name = entry.file_name();
    let name = name.to_str()?;
    let (hub, _) = name.rsplit_once("-port")?;
    if hub != owner {
        return None;
    }
    let path = port_path(name)?;
    let target = fs::canonicalize(entry.path().join("peer")).ok()?;
    let peer = port_path(target.file_name()?.to_str()?)?;
    (path != peer).then_some((path, peer))
}
fn incomplete(device: &mut Device, warnings: &mut Vec<String>, message: impl AsRef<str>) {
    device.complete = false;
    warnings.push(format!("{}: {}", device.path, message.as_ref()));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InterfaceState {
    number: u8,
    alternate: u8,
    count: usize,
}

fn interface_state(path: &Path) -> Option<InterfaceState> {
    Some(InterfaceState {
        number: u8::try_from(hex(&path.join("bInterfaceNumber"))?).ok()?,
        alternate: dec(&path.join("bAlternateSetting"))?,
        count: usize::from(u8::try_from(hex(&path.join("bNumEndpoints"))?).ok()?),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DeviceState {
    config: Option<u8>,
    count: Option<u8>,
    address: Option<u8>,
}

fn device_state(path: &Path) -> DeviceState {
    DeviceState {
        config: dec(&path.join("bConfigurationValue")),
        count: dec(&path.join("bNumInterfaces")),
        address: dec(&path.join("devnum")),
    }
}

fn invalidate(endpoints: &mut Vec<Endpoint>, first: usize) {
    let mut stale = endpoints.split_off(first);
    stale.retain_mut(|ep| {
        if ep.kind == Kind::Bulk {
            // It is no longer known to be selected. Unlike periodic demand,
            // there is no unknown commitment to preserve in the report.
            return false;
        }
        ep.bytes = None;
        ep.interval_us = None;
        ep.transactions = 0;
        true
    });
    endpoints.append(&mut stale);
}

fn finish_interface(device: &mut Device, warnings: &mut Vec<String>, path: &Path, state: InterfaceState, first: usize) -> bool {
    if interface_state(path) == Some(state) {
        return true;
    }
    incomplete(device, warnings, format!("{}: active interface changed during scan", path.display()));
    invalidate(&mut device.endpoints, first);
    false
}

fn finish_device(device: &mut Device, warnings: &mut Vec<String>, path: &Path, state: DeviceState) {
    if device_state(path) != state {
        incomplete(device, warnings, "device or active configuration changed during scan");
        invalidate(&mut device.endpoints, 0);
        device.tt = None;
    }
}

fn controller(root_hub: &Path, bus_root: Option<&Path>) -> Option<String> {
    let target = fs::canonicalize(root_hub).ok()?;
    let parent = target.parent()?;
    // The bus view symlinks to a root hub under its host controller in the
    // device tree. Flat sysfs fixtures do not have this information.
    if target.file_name()? != root_hub.file_name()? || parent == bus_root? {
        return None;
    }
    Some(parent.to_string_lossy().into_owned())
}

fn tt_mode(device_path: &Path, alternate: u8) -> Option<TtMode> {
    // hub.c selects by bDeviceProtocol. In particular, a single-TT hub's
    // interface can report protocol 00 (e.g. Linux xHCI root hubs) or 01.
    match hex(&device_path.join("bDeviceProtocol"))? {
        1 => Some(TtMode::Single),
        2 => match alternate {
            1 => Some(TtMode::Multi),
            // hub.c keeps a single TT if selecting alternate 1 fails.
            0 => Some(TtMode::Single),
            _ => None,
        },
        _ => None,
    }
}

/// Read the directory normally mounted at `/sys/bus/usb/devices`.
/// A device's `complete` flag is false when active periodic demand could not be fully read.
pub fn scan(root: &Path) -> io::Result<Snapshot> {
    let mut names = Vec::new();
    let mut interfaces: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if let Some((owner, config, number)) = interface_name(&name) {
            interfaces.entry(owner).or_default().push((name, config, number));
        } else if device_name(&name) {
            names.push(name);
        }
    }
    names.sort();
    let bus_root = fs::canonicalize(root).ok();
    let controllers: BTreeMap<_, _> = names
        .iter()
        .filter_map(|n| {
            let bus = n.strip_prefix("usb")?;
            controller(&root.join(n), bus_root.as_deref()).map(|c| (bus, c))
        })
        .collect();
    let mut devices = BTreeMap::new();
    let mut observed_peers = BTreeMap::new();
    let mut warnings = Vec::new();
    for name in &names {
        let p = root.join(name);
        let speed_mbps = dec::<f64>(&p.join("speed")).filter(|s| s.is_finite() && *s > 0.0);
        let bus = name.strip_prefix("usb").unwrap_or_else(|| name.split_once('-').unwrap().0);
        let mut d = Device {
            path: name.clone(),
            product: text(&p.join("product")),
            controller: controllers.get(bus).cloned(),
            speed_mbps,
            max_ports: dec(&p.join("maxchild")),
            tt: None,
            endpoints: Vec::new(),
            complete: true,
        };
        if speed_mbps.is_none() {
            incomplete(&mut d, &mut warnings, "missing or invalid negotiated speed");
        }
        let state = device_state(&p);
        if state.config.is_none() || state.count.is_none() {
            incomplete(&mut d, &mut warnings, "missing active configuration or interface count");
        }
        let mut matching = interfaces.remove(name).unwrap_or_default();
        matching.sort_unstable();
        let descriptors = LazyCell::new(|| {
            let config = state.config?;
            let data = fs::read(p.join("descriptors")).ok()?;
            Some(WireDescriptors::parse(&data, config))
        });
        let mut active = 0;
        for (iface_name, configuration, number) in matching {
            if state.config != Some(configuration) {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: configuration mismatch"));
                continue;
            }
            active += 1;
            let ip = root.join(&iface_name);
            let Some(iface) = interface_state(&ip) else {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: missing active interface attributes"));
                continue;
            };
            let InterfaceState {
                number: interface,
                alternate,
                count: endpoint_count,
            } = iface;
            if interface != number {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: interface number mismatch"));
                continue;
            }
            let hub = interface == 0 && d.speed_mbps == Some(480.0) && hex(&ip.join("bInterfaceClass")) == Some(9);
            let tt = hub.then(|| tt_mode(&p, alternate)).flatten();
            let first = d.endpoints.len();
            let entries = match fs::read_dir(&ip) {
                Ok(v) => v,
                Err(_) => {
                    incomplete(&mut d, &mut warnings, format!("{iface_name}: cannot enumerate endpoints"));
                    continue;
                }
            };
            let mut eps = Vec::new();
            let mut failed = false;
            for e in entries {
                match e {
                    Ok(e) if e.file_name().to_string_lossy().starts_with("ep_") => eps.push(e.path()),
                    Ok(e) => {
                        if let Some((port, peer)) = port_peer(&e, name) {
                            observed_peers.insert(port, peer);
                        }
                    }
                    Err(_) => failed = true,
                }
            }
            eps.sort();
            if failed || eps.len() != endpoint_count {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: endpoint count changed or is incomplete"));
            }
            for ep in eps {
                let attrs = hex(&ep.join("bmAttributes")).and_then(|v| u8::try_from(v).ok());
                let Some(attrs) = attrs else {
                    incomplete(&mut d, &mut warnings, format!("{}: missing endpoint type", ep.display()));
                    continue;
                };
                let kind = match attrs & 3 {
                    1 => Kind::Isochronous,
                    2 => Kind::Bulk,
                    3 => Kind::Interrupt,
                    _ => continue,
                };
                let address = hex(&ep.join("bEndpointAddress")).and_then(|v| u8::try_from(v).ok());
                let raw = hex(&ep.join("wMaxPacketSize"));
                let path_address = ep
                    .file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.strip_prefix("ep_"))
                    .and_then(|s| u8::from_str_radix(s, 16).ok());
                let Some(address) = address.filter(|&a| path_address == Some(a) && a & 0x0f != 0 && a & 0x70 == 0) else {
                    let message = format!("{}: missing, mismatched, or invalid endpoint address", ep.display());
                    if kind == Kind::Bulk {
                        warnings.push(format!("{}: {message}", d.path));
                    } else {
                        incomplete(&mut d, &mut warnings, message);
                    }
                    continue;
                };
                if kind == Kind::Bulk {
                    // Bulk has no periodic interval, high-bandwidth multiplier,
                    // or bytes-per-interval companion data to decode.
                    let packet_bytes = raw.filter(|raw| (1..=PACKET_MASK).contains(raw)).unwrap_or_else(|| {
                        warnings.push(format!("{}: {}: missing or invalid bulk max packet size", d.path, ep.display()));
                        0
                    });
                    d.endpoints.push(Endpoint {
                        configuration,
                        interface,
                        alternate,
                        address,
                        kind,
                        bytes: None,
                        interval_us: None,
                        packet_bytes,
                        transactions: 0,
                    });
                    continue;
                }
                let interval = hex(&ep.join("bInterval")).and_then(|v| u8::try_from(v).ok());
                let (Some(raw), Some(interval)) = (raw, interval) else {
                    incomplete(&mut d, &mut warnings, format!("{}: missing periodic endpoint attributes", ep.display()));
                    continue;
                };
                let (bytes, transactions) = payload(d.speed_mbps, attrs, raw, interval, address, || {
                    let descriptors = descriptors.as_ref()?;
                    let endpoint = descriptors.endpoints.get(&(interface, alternate, address))?.as_ref()?;
                    Some((endpoint, descriptors.version))
                });
                let interval_us = d.speed_mbps.and_then(|speed| interval_us(speed, &kind, interval));
                if bytes.is_none() || interval_us.is_none() {
                    incomplete(&mut d, &mut warnings, format!("{}: unknown periodic demand", ep.display()));
                }
                d.endpoints.push(Endpoint {
                    configuration,
                    interface,
                    alternate,
                    address,
                    kind,
                    bytes,
                    interval_us,
                    packet_bytes: raw & PACKET_MASK,
                    transactions,
                });
            }
            if finish_interface(&mut d, &mut warnings, &ip, iface, first) && hub {
                d.tt = tt;
            }
        }
        if state.count.is_some_and(|n| usize::from(n) != active) {
            incomplete(&mut d, &mut warnings, "active interface count changed or is incomplete");
        }
        finish_device(&mut d, &mut warnings, &p, state);
        devices.insert(name.clone(), d);
    }
    // A disappearing hub can leave one direction missing during enumeration.
    let port_peers = observed_peers
        .iter()
        .filter(|(a, b)| observed_peers.get(*b) == Some(*a))
        .map(|(a, b)| (a.clone(), b.clone()))
        .collect();
    Ok(Snapshot { devices, port_peers, warnings })
}

fn interval_us(speed: f64, kind: &Kind, interval: u8) -> Option<u32> {
    if interval == 0 || *kind == Kind::Bulk {
        return None;
    }
    if speed == 1.5 || speed == 12.0 {
        if matches!(kind, Kind::Interrupt) {
            return Some(u32::from(interval) * 1000);
        }
        if speed == 1.5 || interval > 16 {
            return None;
        }
        return 1000u32.checked_shl(u32::from(interval - 1));
    }
    if (speed == 480.0 || speed >= 5000.0) && interval <= 16 {
        return 125u32.checked_shl(u32::from(interval - 1));
    }
    None
}

const PACKET_MASK: u16 = 0x07ff;
const HS_MULT_MASK: u16 = 0x1800;

fn payload<'a>(
    speed: Option<f64>,
    attrs: u8,
    sysfs_packet: u16,
    interval: u8,
    address: u8,
    wire: impl FnOnce() -> Option<(&'a WireEndpoint, Option<u16>)>,
) -> (Option<u32>, u8) {
    let periodic = || {
        let (endpoint, version) = wire()?;
        // sysfs represents the kernel's selected, potentially fixed-up
        // endpoint. Don't silently combine it with conflicting raw fields.
        (endpoint.attrs == attrs && endpoint.packet & PACKET_MASK == sysfs_packet && endpoint.interval == interval).then_some((endpoint, version))
    };
    match speed {
        Some(1.5 | 12.0) if sysfs_packet <= PACKET_MASK => (Some(u32::from(sysfs_packet)), 1),
        Some(480.0) => {
            // Linux endpoint.c uses usb_endpoint_maxp(), hiding bits 12:11.
            // A nonzero field means the sysfs implementation exposed the raw
            // value. Otherwise only the selected binary descriptor tells us
            // whether these bits really encode one transaction or were masked.
            let packet = if sysfs_packet & HS_MULT_MASK != 0 {
                Some(sysfs_packet)
            } else {
                periodic().and_then(|(endpoint, version)| {
                    // eUSB2 HS isochronous IN uses packet size zero as a
                    // sentinel for a different companion, not zero demand.
                    if endpoint.packet == 0 && attrs & 3 == 1 && address & 0x80 != 0 && version == Some(0x0220) {
                        None
                    } else {
                        Some(endpoint.packet)
                    }
                })
            };
            if let Some(packet) = packet.filter(|p| p & !(PACKET_MASK | HS_MULT_MASK) == 0) {
                let transactions = ((packet & HS_MULT_MASK) >> 11) as u8 + 1;
                if transactions <= 3 {
                    return (Some(u32::from(packet & PACKET_MASK) * u32::from(transactions)), transactions);
                }
            }
            // The shared model has a non-optional HS transaction count. No
            // valid HS count is zero; use that sentinel with `bytes: None`.
            (None, 0)
        }
        Some(speed) if speed >= 5000.0 => (periodic().and_then(|(endpoint, _)| endpoint.ss_bytes(speed)), 1),
        _ => (None, 0),
    }
}

fn take_descriptor<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = usize::from(*data.first()?);
    if len < 2 || len > data.len() {
        return None;
    }
    let (descriptor, rest) = data.split_at(len);
    *data = rest;
    Some(descriptor)
}

#[derive(Default)]
struct WireDescriptors {
    version: Option<u16>,
    endpoints: BTreeMap<(u8, u8, u8), Option<WireEndpoint>>,
}

impl WireDescriptors {
    fn parse(mut data: &[u8], config: u8) -> Self {
        let mut result = Self::default();
        // Linux sysfs.c concatenates the device descriptor and each raw
        // configuration. The kernel may export less than raw wTotalLength
        // after truncating damaged data, so don't blindly seek by that length.
        while let Some(desc) = take_descriptor(&mut data) {
            match desc[1] {
                1 if desc.len() >= 18 => result.version = Some(u16::from_le_bytes([desc[2], desc[3]])),
                2 if desc.len() >= 9 && desc[5] == config => {
                    let total = usize::from(u16::from_le_bytes([desc[2], desc[3]]));
                    let rest_len = total.saturating_sub(desc.len()).min(data.len());
                    result.read_config(&data[..rest_len]);
                    // Like usb_set_configuration(), use the first match.
                    break;
                }
                _ => (),
            }
        }
        result
    }

    fn read_config(&mut self, mut data: &[u8]) {
        let mut interface = None;
        while let Some(desc) = take_descriptor(&mut data) {
            match desc[1] {
                // Device, configuration or other-speed configuration: never
                // attach subsequent interfaces/endpoints to this config.
                1 | 2 | 7 => break,
                4 => interface = (desc.len() >= 9).then(|| (desc[2], desc[3])),
                5 if desc.len() >= 7 => {
                    let Some((number, alternate)) = interface else { continue };
                    let endpoint = WireEndpoint::read(desc, data);
                    self.endpoints
                        .entry((number, alternate, desc[2]))
                        .and_modify(|value| *value = None)
                        .or_insert(Some(endpoint));
                }
                _ => (),
            }
        }
    }
}

struct WireEndpoint {
    attrs: u8,
    packet: u16,
    interval: u8,
    companion: Option<(u8, u16)>,
    extended_bytes: Option<u32>,
}

impl WireEndpoint {
    fn read(desc: &[u8], mut rest: &[u8]) -> Self {
        let ss = take_descriptor(&mut rest).filter(|d| d[1] == 0x30 && d.len() >= 6);
        let ssp = ss
            .filter(|d| d[3] & 0x80 != 0)
            .and_then(|_| take_descriptor(&mut rest))
            .filter(|d| d[1] == 0x31 && d.len() >= 8);
        Self {
            attrs: desc[3],
            packet: u16::from_le_bytes([desc[4], desc[5]]),
            interval: desc[6],
            companion: ss.map(|d| (d[3], u16::from_le_bytes([d[4], d[5]]))),
            extended_bytes: ssp.map(|d| u32::from_le_bytes([d[4], d[5], d[6], d[7]])),
        }
    }

    fn ss_bytes(&self, speed: f64) -> Option<u32> {
        let (attrs, bytes) = self.companion?;
        if self.packet > PACKET_MASK {
            return None;
        }
        // Only isochronous endpoints use the SSP flag. If set, the extended
        // companion must immediately follow and supersedes the 16-bit field.
        if self.attrs & 3 == 1 && attrs & 0x80 != 0 {
            (speed >= 10_000.0).then_some(self.extended_bytes).flatten()
        } else {
            Some(u32::from(bytes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    fn config(configuration: u8, body: &[u8]) -> Vec<u8> {
        let [lo, hi] = u16::try_from(9 + body.len()).unwrap().to_le_bytes();
        let mut data = vec![9, 2, lo, hi, 1, configuration, 0, 0x80, 0];
        data.extend_from_slice(body);
        data
    }
    fn interface(number: u8, alternate: u8) -> [u8; 9] {
        [9, 4, number, alternate, 1, 1, 0, 0, 0]
    }
    fn endpoint(addr: u8, attrs: u8, packet: u16, interval: u8) -> [u8; 7] {
        let [lo, hi] = packet.to_le_bytes();
        [7, 5, addr, attrs, lo, hi, interval]
    }
    fn body(number: u8, alternate: u8, addr: u8, packet: u16, interval: u8) -> Vec<u8> {
        let mut bytes = interface(number, alternate).to_vec();
        bytes.extend(endpoint(addr, 1, packet, interval));
        bytes
    }
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let base = std::env::var_os("ISOLS_TEST_TMP")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap().join(".test-agent"));
            let p = base.join(format!("sysfs-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
            let p = self.0.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, bytes).unwrap();
        }
        fn device(&self, speed: &str) {
            self.write("1-1/speed", speed);
            self.write("1-1/bConfigurationValue", "1");
            self.write("1-1/bNumInterfaces", "1");
            self.write("1-1:1.0/bInterfaceNumber", "00");
            self.write("1-1:1.0/bAlternateSetting", "1");
            self.write("1-1:1.0/bNumEndpoints", "01");
            self.write("1-1:1.0/ep_81/bEndpointAddress", "81");
            self.write("1-1:1.0/ep_81/bmAttributes", "01");
            self.write("1-1:1.0/ep_81/wMaxPacketSize", "0246");
            self.write("1-1:1.0/ep_81/bInterval", "01");
        }
        fn scanned_device(&self) -> Device {
            scan(&self.0).unwrap().devices.remove("1-1").unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn active_full_speed_and_missing_endpoint() {
        let f = Fixture::new();
        f.device("12");
        let snapshot = scan(&f.0).unwrap();
        let d = &snapshot.devices["1-1"];
        assert!(d.complete);
        assert_eq!(d.endpoints[0].bytes, Some(582));
        assert_eq!(d.endpoints[0].interval_us, Some(1000));
        fs::remove_file(f.0.join("1-1:1.0/ep_81/bInterval")).unwrap();
        let s = scan(&f.0).unwrap();
        assert!(!s.devices["1-1"].complete);
        assert!(!s.warnings.is_empty());
    }

    #[test]
    fn selected_bulk_endpoint_has_packet_size_but_no_periodic_commitment() {
        let f = Fixture::new();
        f.device("12");
        f.write("1-1:1.0/bNumEndpoints", "02");
        f.write("1-1:1.0/ep_02/bEndpointAddress", "02");
        f.write("1-1:1.0/ep_02/bmAttributes", "02");
        f.write("1-1:1.0/ep_02/wMaxPacketSize", "0040");
        // An unselected alternate can advertise other endpoints; it is not inventory.
        let mut inactive = interface(0, 0).to_vec();
        inactive.extend(endpoint(0x83, 2, 64, 0));
        f.write("1-1/descriptors", config(1, &inactive));

        let s = scan(&f.0).unwrap();
        let d = &s.devices["1-1"];
        assert!(d.complete);
        assert!(s.warnings.is_empty());
        let [bulk, iso] = &d.endpoints[..] else {
            panic!("expected two selected endpoints")
        };
        assert_eq!(bulk.kind, Kind::Bulk);
        assert_eq!((bulk.configuration, bulk.interface, bulk.alternate, bulk.address), (1, 0, 1, 0x02));
        assert_eq!(bulk.direction(), "OUT");
        assert_eq!(bulk.max_packet_bytes(), Some(64));
        assert_eq!((bulk.bytes, bulk.interval_us, bulk.transactions), (None, None, 0));
        assert_eq!(iso.kind, Kind::Isochronous);
        assert_eq!((iso.bytes, iso.interval_us, iso.transactions), (Some(582), Some(1000), 1));

        // If selection changes during the scan, bulk is no longer inventory.
        let mut d = d.clone();
        let iface = f.0.join("1-1:1.0");
        let state = interface_state(&iface).unwrap();
        f.write("1-1:1.0/bAlternateSetting", "0");
        assert!(!finish_interface(&mut d, &mut Vec::new(), &iface, state, 0));
        assert_eq!(d.endpoints.len(), 1);
        assert_eq!(d.endpoints[0].kind, Kind::Isochronous);
        assert_eq!(d.endpoints[0].bytes, None);
    }

    #[test]
    fn missing_bulk_attributes_do_not_taint_periodic_completeness() {
        let f = Fixture::new();
        f.device("480");
        f.write("1-1:1.0/ep_81/bmAttributes", "02");
        f.write("1-1:1.0/ep_81/wMaxPacketSize", "0200");
        fs::remove_file(f.0.join("1-1:1.0/ep_81/bInterval")).unwrap();
        let s = scan(&f.0).unwrap();
        assert!(s.devices["1-1"].complete);
        assert_eq!(s.devices["1-1"].endpoints[0].max_packet_bytes(), Some(512));
        assert!(s.warnings.is_empty());

        fs::remove_file(f.0.join("1-1:1.0/ep_81/wMaxPacketSize")).unwrap();

        let s = scan(&f.0).unwrap();
        let d = &s.devices["1-1"];
        assert!(d.complete);
        assert_eq!(d.endpoints.len(), 1);
        let ep = &d.endpoints[0];
        assert_eq!(ep.kind, Kind::Bulk);
        assert_eq!(ep.direction(), "IN");
        assert_eq!(ep.max_packet_bytes(), None);
        assert_eq!((ep.bytes, ep.interval_us), (None, None));
        assert!(s.warnings.iter().any(|w| w.contains("bulk max packet size")));

        // No reliable direction/address when the sysfs attributes conflict.
        f.write("1-1:1.0/ep_81/bEndpointAddress", "01");
        let s = scan(&f.0).unwrap();
        assert!(s.devices["1-1"].complete);
        assert!(s.devices["1-1"].endpoints.is_empty());
        assert!(s.warnings.iter().any(|w| w.contains("endpoint address")));

        // If the type is missing, a periodic endpoint cannot be ruled out.
        fs::remove_file(f.0.join("1-1:1.0/ep_81/bmAttributes")).unwrap();
        assert!(!f.scanned_device().complete);
    }

    #[test]
    fn masked_high_speed_reads_only_the_selected_endpoint() {
        let f = Fixture::new();
        f.device("480");
        f.write("1-1:1.0/ep_81/wMaxPacketSize", "0400");
        f.write("1-1:1.0/ep_81/bInterval", "04");
        let mut raw = vec![18, 1, 0, 2, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
        raw.extend(config(2, &body(0, 1, 0x81, 0x0400, 4)));
        let mut selected = body(0, 0, 0x81, 0x0400, 4);
        selected.extend(body(1, 1, 0x81, 0x0400, 4));
        selected.extend(body(0, 1, 0x82, 0x0c00, 4));
        selected.extend([3, 0x24, 0]); // class-specific descriptor
        selected.extend(endpoint(0x81, 1, 0x1400, 4));
        raw.extend(config(1, &selected));
        f.write("1-1/descriptors", raw);
        let d = f.scanned_device();
        assert!(d.complete);
        assert_eq!(d.endpoints.len(), 1);
        let ep = &d.endpoints[0];
        assert_eq!((ep.configuration, ep.interface, ep.alternate, ep.address), (1, 0, 1, 0x81));
        assert_eq!((ep.packet_bytes, ep.transactions, ep.bytes, ep.interval_us), (1024, 3, Some(3072), Some(1000)));
    }

    #[test]
    fn high_speed_unknown_is_not_one_transaction() {
        let f = Fixture::new();
        f.device("480");
        let d = f.scanned_device();
        assert!(!d.complete);
        assert_eq!(d.endpoints[0].bytes, None);
        assert_eq!(d.endpoints[0].transactions, 0);
        for (packet, interval) in [(0x1247, 1), (0x1246, 2), (0x1a46, 1)] {
            f.write("1-1/descriptors", config(1, &body(0, 1, 0x81, packet, interval)));
            assert_eq!(f.scanned_device().endpoints[0].bytes, None);
        }
        f.write("1-1/descriptors", config(1, &body(0, 1, 0x81, 0x0246, 1)));
        assert_eq!(f.scanned_device().endpoints[0].bytes, Some(582));
    }

    #[test]
    fn raw_high_speed_sysfs_does_not_require_a_descriptor() {
        let f = Fixture::new();
        f.device("480");
        f.write("1-1:1.0/ep_81/wMaxPacketSize", "1400");
        let d = f.scanned_device();
        assert!(d.complete);
        assert_eq!(d.endpoints[0].bytes, Some(3072));
        assert_eq!(d.endpoints[0].transactions, 3);
        f.write("1-1:1.0/ep_81/wMaxPacketSize", "1c00");
        assert_eq!(f.scanned_device().endpoints[0].bytes, None);
    }

    #[test]
    fn active_hub_tt() {
        let f = Fixture::new();
        f.device("480");
        f.write("1-1/bDeviceProtocol", "01");
        f.write("1-1:1.0/bInterfaceClass", "09");
        f.write("1-1:1.0/bAlternateSetting", "0");
        for protocol in ["00", "01"] {
            f.write("1-1:1.0/bInterfaceProtocol", protocol);
            assert_eq!(f.scanned_device().tt, Some(TtMode::Single));
        }
        f.write("1-1/bDeviceProtocol", "02");
        assert_eq!(f.scanned_device().tt, Some(TtMode::Single));
        f.write("1-1:1.0/bInterfaceProtocol", "02");
        assert_eq!(f.scanned_device().tt, Some(TtMode::Single));
        f.write("1-1:1.0/bAlternateSetting", "1");
        assert_eq!(f.scanned_device().tt, Some(TtMode::Multi));
        fs::remove_file(f.0.join("1-1/bDeviceProtocol")).unwrap();
        assert_eq!(f.scanned_device().tt, None);
    }
    #[test]
    fn superspeed_companion_must_belong_to_the_selected_endpoint() {
        let f = Fixture::new();
        f.device("5000");
        let companion = [6, 0x30, 1, 0, 0x34, 0x04];
        let mut active = body(0, 1, 0x81, 0x0246, 1);
        active.extend(companion);
        f.write("1-1/descriptors", config(1, &active));
        assert_eq!(f.scanned_device().endpoints[0].bytes, Some(0x0434));

        active.truncate(active.len() - companion.len());
        active.extend(endpoint(0x82, 1, 0x0246, 1));
        active.extend(companion);
        f.write("1-1/descriptors", config(1, &active));
        let d = f.scanned_device();
        assert_eq!(d.endpoints[0].bytes, None);
        assert!(!d.complete);
    }

    #[test]
    fn superspeedplus_extended_companion() {
        let f = Fixture::new();
        f.device("10000");
        let mut data = body(0, 1, 0x81, 0x0246, 1);
        data.extend([6, 0x30, 15, 0x80, 0x34, 0x04]);
        data.extend([8, 0x31, 0, 0, 0x78, 0x56, 0x01, 0]);
        f.write("1-1/descriptors", config(1, &data));
        assert_eq!(f.scanned_device().endpoints[0].bytes, Some(0x15678));
        data.pop();
        f.write("1-1/descriptors", config(1, &data));
        assert_eq!(f.scanned_device().endpoints[0].bytes, None);
    }

    #[test]
    fn malformed_descriptors_do_not_leak_selection() {
        let f = Fixture::new();
        f.device("480");
        let mut malformed = interface(0, 1).to_vec();
        malformed.extend([3, 4, 1]); // short interface, not part of (0, 1)
        malformed.extend(endpoint(0x81, 1, 0x1246, 1));
        f.write("1-1/descriptors", config(1, &malformed));
        assert_eq!(f.scanned_device().endpoints[0].bytes, None);

        let mut raw = config(1, &interface(0, 1));
        raw[2] = 250; // the kernel may export less than the raw total
        raw.extend(config(2, &body(0, 1, 0x81, 0x1246, 1)));
        f.write("1-1/descriptors", raw);
        assert_eq!(f.scanned_device().endpoints[0].bytes, None);

        let mut advertised = config(2, &[3, 0x24, 0]);
        advertised[2] = 250;
        advertised.extend(config(1, &body(0, 1, 0x81, 0x0a46, 1)));
        f.write("1-1/descriptors", advertised);
        assert_eq!(f.scanned_device().endpoints[0].bytes, Some(1164));
    }

    #[test]
    fn controllers_require_a_target_outside_the_flat_bus_view() {
        let f = Fixture::new();
        f.device("12");
        fs::create_dir(f.0.join("usb1")).unwrap();
        assert_eq!(f.scanned_device().controller, None);
        fs::remove_dir(f.0.join("usb1")).unwrap();
        fs::create_dir_all(f.0.join("tree/0000:02:00.0/usb1")).unwrap();
        std::os::unix::fs::symlink("tree/0000:02:00.0/usb1", f.0.join("usb1")).unwrap();
        assert!(f.scanned_device().controller.unwrap().ends_with("/0000:02:00.0"));
    }

    #[test]
    fn observed_interface_and_device_races_discard_demand() {
        let f = Fixture::new();
        f.device("12");
        let iface = f.0.join("1-1:1.0");
        let state = interface_state(&iface).unwrap();
        let mut d = f.scanned_device();
        assert!(d.complete);
        f.write("1-1:1.0/bAlternateSetting", "0");
        let mut warnings = Vec::new();
        assert!(!finish_interface(&mut d, &mut warnings, &iface, state, 0));
        assert!(!d.complete);
        assert_eq!((d.endpoints[0].bytes, d.endpoints[0].interval_us), (None, None));

        let mut d = f.scanned_device();
        d.tt = Some(TtMode::Multi);
        let path = f.0.join("1-1");
        let state = device_state(&path);
        f.write("1-1/bConfigurationValue", "2");
        finish_device(&mut d, &mut warnings, &path, state);
        assert!(!d.complete);
        assert_eq!(d.endpoints[0].bytes, None);
        assert_eq!(d.tt, None);
        assert_eq!(warnings.len(), 2);
    }
    #[test]
    fn interval_encodings() {
        assert_eq!(interval_us(12.0, &Kind::Interrupt, 3), Some(3000));
        assert_eq!(interval_us(12.0, &Kind::Isochronous, 3), Some(4000));
        assert_eq!(interval_us(480.0, &Kind::Interrupt, 12), Some(256000));
        assert_eq!(interval_us(1.5, &Kind::Isochronous, 1), None);
    }
}
