//! Read-only snapshots of the active Linux USB sysfs topology.

use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};
use std::{collections::BTreeMap, fs, io, path::Path};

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
fn interface_owner(s: &str) -> Option<String> {
    let (name, suffix) = s.split_once(':')?;
    let (config, iface) = suffix.split_once('.')?;
    if config.is_empty() || iface.is_empty() || !config.bytes().all(|b| b.is_ascii_digit()) || !iface.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some((bus, "0")) = name.split_once('-') {
        return Some(format!("usb{bus}"));
    }
    device_name(name).then(|| name.to_owned())
}
fn incomplete(device: &mut Device, warnings: &mut Vec<String>, message: impl AsRef<str>) {
    device.complete = false;
    warnings.push(format!("{}: {}", device.path, message.as_ref()));
}

/// Read the directory normally mounted at `/sys/bus/usb/devices`.
/// A device's `complete` flag is false when active demand could not be fully read.
pub fn scan(root: &Path) -> io::Result<Snapshot> {
    let mut names = Vec::new();
    for entry in fs::read_dir(root)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    let mut devices = BTreeMap::new();
    let mut warnings = Vec::new();
    for name in names.iter().filter(|n| device_name(n)) {
        let p = root.join(name);
        let speed_mbps = dec::<f64>(&p.join("speed")).filter(|s| s.is_finite() && *s > 0.0);
        let root_hub = if name.starts_with("usb") {
            name.clone()
        } else {
            format!("usb{}", name.split_once('-').unwrap().0)
        };
        let controller = fs::canonicalize(root.join(root_hub))
            .ok()
            .and_then(|p| p.parent()?.file_name().map(|s| s.to_string_lossy().into_owned()));
        let mut d = Device {
            path: name.clone(),
            product: text(&p.join("product")),
            controller,
            speed_mbps,
            max_ports: dec(&p.join("maxchild")),
            tt: None,
            endpoints: Vec::new(),
            complete: true,
        };
        if speed_mbps.is_none() {
            incomplete(&mut d, &mut warnings, "missing or invalid negotiated speed");
        }
        let config = dec::<u8>(&p.join("bConfigurationValue"));
        let count = dec::<usize>(&p.join("bNumInterfaces"));
        if config.is_none() || count.is_none() {
            incomplete(&mut d, &mut warnings, "missing active configuration or interface count");
        }
        let matching: Vec<_> = names.iter().filter(|n| interface_owner(n).as_deref() == Some(name)).collect();
        if count.is_some_and(|n| n != matching.len()) {
            incomplete(&mut d, &mut warnings, "active interface count changed or is incomplete");
        }
        let descriptors = fs::read(p.join("descriptors")).ok();
        for iface_name in matching {
            let ip = root.join(iface_name);
            let Some(configuration) = config else {
                continue;
            };
            let suffix_config = iface_name
                .split_once(':')
                .and_then(|(_, s)| s.split_once('.'))
                .and_then(|(s, _)| s.parse::<u8>().ok());
            if suffix_config != Some(configuration) {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: configuration mismatch"));
                continue;
            }
            let interface = hex(&ip.join("bInterfaceNumber")).and_then(|x| u8::try_from(x).ok());
            let alternate = dec::<u8>(&ip.join("bAlternateSetting"));
            let endpoint_count = hex(&ip.join("bNumEndpoints")).map(usize::from);
            let (Some(interface), Some(alternate), Some(endpoint_count)) = (interface, alternate, endpoint_count) else {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: missing active interface attributes"));
                continue;
            };
            if hex(&ip.join("bInterfaceClass")) == Some(9) && d.speed_mbps == Some(480.0) {
                d.tt = match hex(&ip.join("bInterfaceProtocol")) {
                    Some(1) => Some(TtMode::Single),
                    Some(2) => Some(TtMode::Multi),
                    _ => None,
                };
            }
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
                    Ok(_) => (),
                    Err(_) => failed = true,
                }
            }
            eps.sort();
            if failed || eps.len() != endpoint_count {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: endpoint count changed or is incomplete"));
            }
            for ep in eps {
                let attrs = hex(&ep.join("bmAttributes"));
                let Some(attrs) = attrs else {
                    incomplete(&mut d, &mut warnings, format!("{}: missing endpoint type", ep.display()));
                    continue;
                };
                let kind = match attrs & 3 {
                    1 => Kind::Isochronous,
                    3 => Kind::Interrupt,
                    _ => continue,
                };
                let address = hex(&ep.join("bEndpointAddress")).and_then(|v| u8::try_from(v).ok());
                let raw = hex(&ep.join("wMaxPacketSize"));
                let interval = hex(&ep.join("bInterval")).and_then(|v| u8::try_from(v).ok());
                let (Some(address), Some(raw), Some(interval)) = (address, raw, interval) else {
                    incomplete(&mut d, &mut warnings, format!("{}: missing periodic endpoint attributes", ep.display()));
                    continue;
                };
                let packet_bytes = raw & 0x7ff;
                let high_speed = d.speed_mbps == Some(480.0);
                let super_speed = d.speed_mbps.is_some_and(|s| s >= 5000.0);
                let transactions = if high_speed { (((raw >> 11) & 3) + 1) as u8 } else { 1 };
                let interval_us = d.speed_mbps.and_then(|speed| interval_us(speed, &kind, interval));
                let bytes = if super_speed {
                    descriptors
                        .as_deref()
                        .and_then(|data| companion(data, configuration, interface, alternate, address, raw, interval, attrs as u8))
                } else if d.speed_mbps.is_some() && (!high_speed || transactions <= 3) {
                    Some(u32::from(packet_bytes) * u32::from(transactions))
                } else {
                    None
                };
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
                    packet_bytes,
                    transactions,
                });
            }
            // Detect an alternate switch during endpoint enumeration.
            if dec::<u8>(&ip.join("bAlternateSetting")) != Some(alternate) {
                incomplete(&mut d, &mut warnings, format!("{iface_name}: alternate changed during scan"));
                for e in &mut d.endpoints {
                    if e.interface == interface {
                        e.bytes = None;
                        e.interval_us = None;
                    }
                }
            }
        }
        if dec::<u8>(&p.join("bConfigurationValue")) != config {
            incomplete(&mut d, &mut warnings, "configuration changed during scan");
            for e in &mut d.endpoints {
                e.bytes = None;
                e.interval_us = None;
            }
        }
        devices.insert(name.clone(), d);
    }
    Ok(Snapshot { devices, warnings })
}

fn interval_us(speed: f64, kind: &Kind, interval: u8) -> Option<u32> {
    if interval == 0 {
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

// Find a companion immediately following the matching active endpoint. The
// extended companion's dwBytesPerInterval supersedes the 16-bit field.
fn companion(data: &[u8], config: u8, interface: u8, alternate: u8, address: u8, packet: u16, interval: u8, attrs: u8) -> Option<u32> {
    let mut pos = 0;
    let mut selected_config = false;
    let mut selected_interface = false;
    let mut found = false;
    while pos + 2 <= data.len() {
        let len = data[pos] as usize;
        if len < 2 || pos + len > data.len() {
            return None;
        }
        let d = &data[pos..pos + len];
        match d[1] {
            2 if len >= 9 => {
                selected_config = d[5] == config;
                selected_interface = false;
            }
            4 if len >= 9 => selected_interface = selected_config && d[2] == interface && d[3] == alternate,
            5 if len >= 7 => {
                found = selected_interface && d[2] == address && d[3] == attrs && u16::from_le_bytes([d[4], d[5]]) == packet && d[6] == interval;
            }
            0x30 if found && len >= 6 => {
                let ordinary = u16::from_le_bytes([d[4], d[5]]) as u32;
                // USB 3.2 SSP isochronous companion presence is bit 7.
                if d[3] & 0x80 != 0 {
                    let next = pos + len;
                    if next + 8 > data.len() || data[next] < 8 || data[next + 1] != 0x31 || next + data[next] as usize > data.len() {
                        return None;
                    }
                    return Some(u32::from_le_bytes(data[next + 4..next + 8].try_into().ok()?));
                }
                return Some(ordinary);
            }
            _ => {
                if found {
                    return None;
                }
            }
        }
        pos += len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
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
    fn active_hub_tt_and_high_bandwidth() {
        let f = Fixture::new();
        f.device("480");
        f.write("1-1:1.0/bInterfaceClass", "09");
        f.write("1-1:1.0/bInterfaceProtocol", "02");
        f.write("1-1:1.0/ep_81/wMaxPacketSize", "1400");
        f.write("1-1:1.0/ep_81/bInterval", "04");
        let s = scan(&f.0).unwrap();
        let d = &s.devices["1-1"];
        assert!(matches!(d.tt, Some(TtMode::Multi)));
        assert_eq!(d.endpoints[0].bytes, Some(3072));
        assert_eq!(d.endpoints[0].interval_us, Some(1000));
    }
    #[test]
    fn superspeed_companion_and_missing_companion() {
        let f = Fixture::new();
        f.device("5000");
        let mut bytes = vec![
            9, 2, 0, 0, 1, 1, 0, 0, 0, 9, 4, 0, 1, 1, 0, 0, 0, 0, 7, 5, 0x81, 1, 0x46, 2, 1, 6, 0x30, 1, 0, 0x34, 0x12,
        ];
        f.write("1-1/descriptors", &bytes);
        let s = scan(&f.0).unwrap();
        assert_eq!(s.devices["1-1"].endpoints[0].bytes, Some(0x1234));
        bytes.truncate(bytes.len() - 6);
        f.write("1-1/descriptors", bytes);
        let s = scan(&f.0).unwrap();
        assert_eq!(s.devices["1-1"].endpoints[0].bytes, None);
        assert!(!s.devices["1-1"].complete);
    }
    #[test]
    fn interval_encodings() {
        assert_eq!(interval_us(12.0, &Kind::Interrupt, 3), Some(3000));
        assert_eq!(interval_us(12.0, &Kind::Isochronous, 3), Some(4000));
        assert_eq!(interval_us(480.0, &Kind::Interrupt, 12), Some(256000));
        assert_eq!(interval_us(1.5, &Kind::Isochronous, 1), None);
    }
}
