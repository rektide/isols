use isols_budget::{
    Basis, Link,
    model::{ModeledSpeed, SUPER_SPEED_MBPS, modeled_speed},
};
use isols_usb::{Device, Snapshot, TtMode};
use std::collections::BTreeMap;

/// Compact TT labels from the original topology and all its selected endpoints.
pub(crate) struct Badges(BTreeMap<String, String>);

impl Badges {
    /// Both inputs describe the same snapshot, before any endpoint-kind filter.
    pub(crate) fn new(usb: &Snapshot, links: &[Link]) -> Self {
        let mut badges = BTreeMap::new();
        let mut hubs = BTreeMap::<&str, Hub>::new();
        for link in links.iter().filter(|l| l.parent.is_some()) {
            let path = link.path.as_str();
            let dev = &usb.devices[path];
            let speed = dev.speed_mbps.and_then(modeled_speed);
            if speed == Some(ModeledSpeed::High) {
                if dev.tt.is_some() || link.is_hub {
                    hubs.entry(path).or_default();
                }
                continue;
            }
            if dev.speed_mbps.is_some_and(|s| s >= SUPER_SPEED_MBPS) {
                continue;
            }

            let slow = matches!(speed, Some(ModeledSpeed::Low | ModeledSpeed::Full));
            match boundary(usb, path, slow) {
                Boundary::None => {}
                Boundary::Unknown if slow => {
                    badges.insert(path.to_owned(), "[TT unknown]".to_owned());
                }
                Boundary::Unknown => {}
                Boundary::Hub { hub, port, confirmed } => {
                    let summary = hubs.entry(hub).or_default();
                    let entry = summary.ports.entry(port).or_default();
                    if confirmed {
                        entry.used = true;
                        // The translator serves these transactions on the slow side.
                        // Count only this device's own contributions, not traffic
                        // the link also reports for downstream devices.
                        summary.unknown_demand |= !link.complete;
                        for c in link.contributors.iter().filter(|c| c.device == path) {
                            match c.basis {
                                Basis::Modeled => entry.us += c.us,
                                _ => summary.unknown_demand = true,
                            }
                        }
                    } else {
                        summary.unknown_demand = true;
                    }
                    if slow {
                        let badge = match (confirmed, usb.devices[hub].tt) {
                            (true, Some(TtMode::Single)) => "[TT shared]".to_owned(),
                            (true, Some(TtMode::Multi)) => format!("[TT port {port}]"),
                            _ => "[TT unknown]".to_owned(),
                        };
                        badges.insert(path.to_owned(), badge);
                    }
                }
            }
        }

        for (path, hub) in hubs {
            badges.insert(path.to_owned(), hub.badge(&usb.devices[path]));
        }
        Self(badges)
    }

    pub(crate) fn badge(&self, path: &str) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }
}

enum Boundary<'a> {
    None,
    Unknown,
    Hub { hub: &'a str, port: u8, confirmed: bool },
}

/// The slow child immediately below a 480M hub occupies its port; farther
/// descendants use that same translator. Missing links/speeds may hide a
/// different boundary. Don't cross a known SuperSpeed edge or the root port.
fn boundary<'a>(usb: &Snapshot, mut path: &'a str, mut confirmed: bool) -> Boundary<'a> {
    while let Some((parent, port)) = path.rsplit_once('.') {
        let speed = usb.devices.get(parent).and_then(|d| d.speed_mbps);
        match speed.and_then(modeled_speed) {
            Some(ModeledSpeed::High) => {
                return match port.parse() {
                    Ok(port) => Boundary::Hub { hub: parent, port, confirmed },
                    Err(_) => Boundary::Unknown,
                };
            }
            Some(ModeledSpeed::Low | ModeledSpeed::Full) => {}
            None if speed.is_some_and(|s| s >= SUPER_SPEED_MBPS) => break,
            None => confirmed = false,
        }
        path = parent;
    }
    if confirmed { Boundary::None } else { Boundary::Unknown }
}

#[derive(Default)]
struct Port {
    used: bool,
    us: f64,
}

#[derive(Default)]
struct Hub {
    ports: BTreeMap<u8, Port>,
    unknown_demand: bool,
}

impl Hub {
    fn badge(&self, dev: &Device) -> String {
        let Some(mode) = dev.tt else { return "[TT unknown]".to_owned() };
        let used = self.ports.values().filter(|port| port.used).count();
        let uncertain = used < self.ports.len();
        let used = match (mode, used, uncertain) {
            (_, 0, true) => "?".to_owned(),
            (TtMode::Single, count, _) => usize::from(count > 0).to_string(),
            (TtMode::Multi, count, true) => format!("{count}+"),
            (_, count, false) => count.to_string(),
        };
        let total = match mode {
            TtMode::Single => "1".to_owned(),
            TtMode::Multi => dev
                .max_ports
                .filter(|&ports| ports > 0)
                .map_or_else(|| "?".to_owned(), |ports| ports.to_string()),
        };
        let mut badge = format!("[TT {used} used / {total} total");
        if self.unknown_demand {
            badge.push_str(" · max unknown");
        } else {
            let us = match mode {
                TtMode::Single => self.ports.values().map(|port| port.us).sum(),
                TtMode::Multi => self.ports.values().map(|port| port.us).fold(0.0, f64::max),
            };
            if us > 0.0 {
                let pct = us / 10.0; // % of the 1 ms slow-side frame
                let pct = if pct < 0.005 { "<0.01%".to_owned() } else { format!("{pct:.2}%") };
                badge.push_str(&format!(" · max {pct}"));
                if mode == TtMode::Multi {
                    let mut winners = self.ports.iter().filter(|(_, port)| port.us == us);
                    if let Some((&port, _)) = winners.next()
                        && winners.next().is_none()
                    {
                        badge.push_str(&format!(" port {port}"));
                    }
                }
            }
        }
        badge.push(']');
        badge
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isols_usb::{Endpoint, Kind};

    fn add(usb: &mut Snapshot, path: &str, speed: f64, ports: u8, tt: Option<TtMode>, endpoints: Vec<Endpoint>) {
        usb.devices.insert(
            path.to_owned(),
            Device {
                path: path.to_owned(),
                product: None,
                controller: None,
                speed_mbps: Some(speed),
                max_ports: Some(ports),
                tt,
                endpoints,
                complete: true,
            },
        );
    }

    fn ep(kind: Kind, bytes: Option<u16>) -> Endpoint {
        Endpoint {
            configuration: 1,
            interface: 0,
            alternate: 0,
            address: 1,
            kind,
            bytes: bytes.map(u32::from),
            interval_us: (kind != Kind::Bulk).then_some(1000),
            packet_bytes: bytes.unwrap_or(64),
            transactions: u8::from(kind != Kind::Bulk),
        }
    }

    fn badges(usb: &Snapshot) -> Badges {
        Badges::new(usb, &isols_budget::links(usb))
    }

    #[test]
    fn counts_bulk_idle_and_zero_bandwidth_devices_but_not_faster_links() {
        let mut usb = Snapshot::default();
        add(&mut usb, "usb1", 480.0, 4, Some(TtMode::Multi), vec![]);
        add(&mut usb, "1-1", 480.0, 5, Some(TtMode::Multi), vec![]);
        add(&mut usb, "1-1.1", 12.0, 0, None, vec![ep(Kind::Bulk, None)]);
        add(&mut usb, "1-1.2", 12.0, 0, None, vec![ep(Kind::Isochronous, Some(0))]);
        add(&mut usb, "1-1.3", 1.5, 0, None, vec![]);
        add(&mut usb, "1-1.4", 480.0, 2, Some(TtMode::Single), vec![]);
        add(&mut usb, "1-1.4.1", 12.0, 0, None, vec![ep(Kind::Interrupt, Some(64))]);
        add(&mut usb, "1-2", 12.0, 0, None, vec![]);
        add(&mut usb, "2-1", 5000.0, 2, Some(TtMode::Multi), vec![]);
        add(&mut usb, "2-1.1", 12.0, 0, None, vec![]);
        let b = badges(&usb);
        assert_eq!(b.badge("1-1"), Some("[TT 3 used / 5 total]"));
        assert_eq!(b.badge("1-1.1"), Some("[TT port 1]"));
        assert_eq!(b.badge("1-1.2"), Some("[TT port 2]"));
        assert_eq!(b.badge("1-1.3"), Some("[TT port 3]"));
        assert_eq!(b.badge("1-1.4"), Some("[TT 1 used / 1 total · max 6.02%]"));
        assert_eq!(b.badge("1-1.4.1"), Some("[TT shared]"));
        for path in ["usb1", "1-2", "2-1", "2-1.1"] {
            assert_eq!(b.badge(path), None, "{path}");
        }
    }

    #[test]
    fn nested_slow_devices_share_one_boundary_port_and_single_tt_sums_ports() {
        let mut usb = Snapshot::default();
        add(&mut usb, "1-1", 480.0, 4, Some(TtMode::Multi), vec![]);
        add(&mut usb, "1-1.1", 12.0, 2, None, vec![]);
        add(&mut usb, "1-1.1.1", 12.0, 0, None, vec![ep(Kind::Interrupt, Some(64))]);
        add(&mut usb, "1-1.1.2", 1.5, 0, None, vec![ep(Kind::Interrupt, Some(8))]);
        add(&mut usb, "1-1.2", 12.0, 0, None, vec![ep(Kind::Interrupt, Some(64))]);

        let b = badges(&usb);
        assert_eq!(b.badge("1-1"), Some("[TT 2 used / 4 total · max 17.74% port 1]"));
        for path in ["1-1.1", "1-1.1.1", "1-1.1.2"] {
            assert_eq!(b.badge(path), Some("[TT port 1]"));
        }

        usb.devices.get_mut("1-1").unwrap().tt = Some(TtMode::Single);
        let b = badges(&usb);
        assert_eq!(b.badge("1-1"), Some("[TT 1 used / 1 total · max 23.77%]"));
        for path in ["1-1.1", "1-1.1.1", "1-1.1.2", "1-1.2"] {
            assert_eq!(b.badge(path), Some("[TT shared]"));
        }
    }

    #[test]
    fn unknown_mode_routes_and_periodic_demand_do_not_guess_a_winning_port() {
        let mut usb = Snapshot::default();
        add(&mut usb, "1-1", 480.0, 4, Some(TtMode::Multi), vec![]);
        add(&mut usb, "1-1.1", 12.0, 0, None, vec![ep(Kind::Isochronous, Some(400))]);
        add(&mut usb, "1-1.2", 12.0, 0, None, vec![ep(Kind::Interrupt, None)]);
        add(&mut usb, "1-1.3.1", 12.0, 0, None, vec![]);
        add(&mut usb, "1-2", 480.0, 2, None, vec![]);
        add(&mut usb, "1-2.1", 12.0, 0, None, vec![]);

        let b = badges(&usb);
        assert_eq!(b.badge("1-1"), Some("[TT 2+ used / 4 total · max unknown]"));
        assert_eq!(b.badge("1-1.3.1"), Some("[TT unknown]"));
        assert_eq!(b.badge("1-2"), Some("[TT unknown]"));
        assert_eq!(b.badge("1-2.1"), Some("[TT unknown]"));

        usb.devices.remove("1-1.3.1");
        let b = badges(&usb);
        assert_eq!(b.badge("1-1"), Some("[TT 2 used / 4 total · max unknown]"));
        assert_eq!(b.badge("1-1.2"), Some("[TT port 2]"));
    }
}
