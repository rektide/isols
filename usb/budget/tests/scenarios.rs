//! Scenario tests against the README's host: modeled percentages, payload
//! lower bounds on faster segments, transaction translators (per-port,
//! shared, nested full-speed hubs, low-speed-through-full-speed),
//! zero-bandwidth alternates, unknown demand, root hubs as logical nodes,
//! and pure hypothetical moves with their validations.

use isols_budget::{Basis, HubTt, Link, TtKey, links, moved};
use isols_usb::{Device, Endpoint, Kind, Snapshot, TtMode};

const EHCI: &str = "ehci-pci-0000:00:1d.0";
const EHCI2: &str = "ehci-pci-0000:00:1a.0";
const XHCI: &str = "xhci-pci-0000:00:14.0";

fn endpoint(address: u8, kind: Kind, bytes: Option<u32>, interval_us: Option<u32>, packet_bytes: u16, transactions: u8) -> Endpoint {
    Endpoint {
        configuration: 1,
        interface: 1,
        alternate: 1,
        address,
        kind,
        bytes,
        interval_us,
        packet_bytes,
        transactions,
    }
}

fn device(path: &str, product: Option<&str>, speed: Option<f64>, max_ports: Option<u8>, tt: Option<TtMode>, endpoints: Vec<Endpoint>) -> Device {
    Device {
        path: path.to_string(),
        product: product.map(str::to_string),
        controller: None,
        speed_mbps: speed,
        max_ports,
        tt,
        endpoints,
        complete: true,
    }
}

fn root_hub(bus: u8, ports: u8, speed: f64, controller: &str) -> Device {
    Device {
        controller: Some(controller.to_string()),
        ..device(&format!("usb{bus}"), Some("Root hub"), Some(speed), Some(ports), None, Vec::new())
    }
}

fn snapshot(devices: Vec<Device>) -> Snapshot {
    Snapshot {
        devices: devices.into_iter().map(|d| (d.path.clone(), d)).collect(),
        warnings: Vec::new(),
    }
}

fn find<'a>(links: &'a [Link], path: &str) -> &'a Link {
    links.iter().find(|l| l.path == path).unwrap_or_else(|| panic!("no link {path}"))
}

fn approx(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "actual {actual} vs expected {expected}");
}

/// The README's host: a FiiO DAC at `1-3`, a multi-TT 480 hub at `1-1`
/// with a Bluetooth dongle on port 4.
fn host() -> Snapshot {
    snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device(
            "1-1.4",
            Some("Bluetooth dongle"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x83, Kind::Interrupt, Some(16), Some(1_000), 16, 0)],
        ),
        device(
            "1-3",
            Some("FiiO E10"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
    ])
}

#[test]
fn readme_percentages_on_the_direct_root_port() {
    let ls = links(&host());
    let fiio = find(&ls, "1-3");
    assert_eq!(fiio.parent.as_deref(), Some("usb1"));
    assert_eq!(fiio.depth, 1);
    assert_eq!(fiio.product.as_deref(), Some("FiiO E10"));
    assert_eq!(fiio.speed_mbps, Some(12.0));
    assert_eq!(fiio.periodic_budget_us_per_frame, Some(900.0));
    approx(fiio.iso_modeled_us, 461.313);
    approx(fiio.iso_payload_us, 0.0);
    assert_eq!(fiio.iso_unknown, 0);
    approx(fiio.iso_pct_of_frame, 46.1313);
    approx(fiio.iso_pct_of_periodic.expect("budget known"), 51.257);
    // Direct root port: no external TT on this path, no hub uplink charged.
    assert_eq!(fiio.translator, None);
    assert!(fiio.peak_unknown);
    assert_eq!(fiio.contributors.len(), 1);
    let c = &fiio.contributors[0];
    assert_eq!(c.basis, Basis::Modeled);
    assert_eq!(c.direction, "OUT");
    assert_eq!(c.device, "1-3");
    assert!(c.note.is_none());
}

#[test]
fn root_hubs_are_logical_nodes_not_links() {
    // Give the root hub a status endpoint: it must never be charged.
    let s = snapshot(vec![
        Device {
            endpoints: vec![endpoint(0x81, Kind::Interrupt, Some(2), Some(255_000), 2, 0)],
            ..root_hub(1, 6, 480.0, EHCI)
        },
        device(
            "1-3",
            Some("FiiO E10"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
        device(
            "1-4",
            Some("X-Fi Surround 5.1 Pro"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(294), Some(1_000), 294, 0)],
        ),
    ]);
    let ls = links(&s);
    assert!(ls.iter().all(|l| l.path != "usb1"), "root hubs produce no link");
    // Root-port links stay independent: no summing across them.
    let fiio = find(&ls, "1-3");
    let xfi = find(&ls, "1-4");
    approx(fiio.iso_modeled_us, 461.313);
    approx(xfi.iso_modeled_us, 236.757); // 6265+1000+(8354*(31+10*2744))/1000
    // The controller stays visible on each physical link.
    assert_eq!(fiio.controller.as_deref(), Some(EHCI));
    // Root-hub status endpoints charge nothing anywhere.
    assert!(ls.iter().all(|l| l.contributors.iter().all(|c| c.device != "usb1")));
    // The snapshot preserves the tree node itself.
    assert!(s.devices.contains_key("usb1"));
}

#[test]
fn interrupt_subtotals_stay_separate_from_isochronous() {
    let ls = links(&host());
    let bt = find(&ls, "1-1.4");
    approx(bt.int_modeled_us, 22.813);
    approx(bt.iso_modeled_us, 0.0);
    assert_eq!(
        bt.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(4)
        })
    );

    let hub = find(&ls, "1-1");
    assert_eq!(hub.hub_tt, Some(HubTt::Multi));
    assert!(hub.is_hub);
    approx(hub.int_modeled_us, 0.0);
    // Split payload bound onto the hub uplink: 16 * 8 / 480 µs per frame.
    approx(hub.int_payload_us, 128.0 / 480.0);
    approx(hub.iso_payload_us, 0.0);
    assert_eq!(hub.controller.as_deref(), Some(EHCI));
}

#[test]
fn busiest_link_ranks_first() {
    let ls = links(&host());
    let paths: Vec<&str> = ls.iter().map(|l| l.path.as_str()).collect();
    assert_eq!(paths, vec!["1-3", "1-1.4", "1-1"]);
    approx(ls[0].total_periodic_us(), 461.313);
}

#[test]
fn bulk_inventory_does_not_change_periodic_ranking_or_tt_load() {
    let mut s = host();
    for (path, speed) in [("1-1.2", Some(12.0)), ("1-4", Some(480.0)), ("1-5", None)] {
        s.devices.insert(path.into(), device(path, None, speed, None, None, Vec::new()));
    }
    let without_bulk = links(&s);

    for (path, address, packet_size) in [
        ("1-1.4", 0x02, 64), // mixed periodic and bulk device
        ("1-1.2", 0x81, 64), // bulk only, behind a TT
        ("1-4", 0x81, 512),  // high-speed bulk-only direct root port
        ("1-4", 0x02, 0),    // unknown packet size
        ("1-5", 0x02, 64),   // unknown speed
        ("usb1", 0x81, 512), // logical hub, never a link
    ] {
        s.devices
            .get_mut(path)
            .unwrap()
            .endpoints
            .push(endpoint(address, Kind::Bulk, None, None, packet_size, 0));
    }
    let mut ls = links(&s);

    let hub = find(&ls, "1-1");
    let mixed = find(&ls, "1-1.4");
    let full_speed_bulk = find(&ls, "1-1.2");
    assert_eq!(mixed.contributors.len(), 1);
    assert_eq!(mixed.contributors[0].kind, Kind::Interrupt);
    assert!(full_speed_bulk.contributors.is_empty());
    assert_eq!(hub.tt.as_ref().unwrap().translators.len(), 1);
    assert_eq!(hub.tt.as_ref().unwrap().translators[0].devices, vec!["1-1.4"]);
    assert_eq!(mixed.bulk_endpoints.len(), 1);
    assert_eq!(full_speed_bulk.bulk_endpoints.len(), 1);
    assert_eq!(hub.bulk_endpoints.len(), 2);
    for (routed, own) in hub.bulk_endpoints.iter().zip([&full_speed_bulk.bulk_endpoints[0], &mixed.bulk_endpoints[0]]) {
        assert_eq!(
            (&routed.device, routed.interface, routed.alternate, routed.address),
            (&own.device, 1, 1, own.address)
        );
        assert_eq!(routed.direction, own.direction);
        assert_eq!(routed.packet_bytes, Some(64));
        approx(own.payload_us_per_max_packet.unwrap(), 512.0 / 12.0);
        approx(routed.payload_us_per_max_packet.unwrap(), 512.0 / 480.0);
    }
    assert_eq!(full_speed_bulk.bulk_endpoints[0].direction, "IN");
    assert_eq!(mixed.bulk_endpoints[0].direction, "OUT");

    let hs = find(&ls, "1-4");
    assert_eq!(hs.bulk_endpoints.len(), 2);
    assert_eq!(hs.bulk_endpoints[0].address, 0x02);
    assert_eq!(hs.bulk_endpoints[0].packet_bytes, None);
    assert_eq!(hs.bulk_endpoints[0].payload_us_per_max_packet, None);
    assert_eq!(hs.bulk_endpoints[1].packet_bytes, Some(512));
    approx(hs.bulk_endpoints[1].payload_us_per_max_packet.unwrap(), 8.533_333_333);
    let unknown_speed = &find(&ls, "1-5").bulk_endpoints[0];
    assert_eq!(unknown_speed.packet_bytes, Some(64));
    assert_eq!(unknown_speed.payload_us_per_max_packet, None);

    // In the entire ranked report, only the separate bulk inventory changed.
    for link in &mut ls {
        link.bulk_endpoints.clear();
    }
    assert_eq!(ls, without_bulk);
}

#[test]
fn the_readme_move_shows_translator_and_uplink_split() {
    let s = host();
    let after = moved(&s, "1-3", "1-1.2").expect("move is valid");
    // Purity and hypothesis marking.
    assert!(s.devices.contains_key("1-3"));
    assert!(!s.devices.contains_key("1-1.2"));
    assert_eq!(s.warnings.len(), 0);
    assert!(after.warnings.len() == 1 && after.warnings[0].starts_with("hypothetical"));
    let moved_dev = after.devices.get("1-1.2").expect("re-keyed");
    assert_eq!(moved_dev.path, "1-1.2");
    assert_eq!(moved_dev.endpoints, s.devices["1-3"].endpoints);
    assert_eq!(after.devices.get("1-3"), None);

    let ls = links(&after);
    assert!(ls.iter().all(|l| l.path != "1-3"));
    let fiio = find(&ls, "1-1.2");
    assert_eq!(fiio.parent.as_deref(), Some("1-1"));
    assert_eq!(fiio.depth, 2);
    approx(fiio.iso_modeled_us, 461.313);
    assert_eq!(
        fiio.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(2)
        })
    );

    let hub = find(&ls, "1-1");
    // Uplink payload bound: 582 * 8 / 480 = 9.7 µs per frame, split
    // reservation unknown.
    approx(hub.iso_payload_us, 9.7);
    approx(hub.iso_modeled_us, 0.0);
    let report = hub.tt.as_ref().expect("hub carries TT report");
    assert_eq!(report.mode, HubTt::Multi);
    assert_eq!(report.translators.len(), 2);
    assert_eq!(report.translators[0].port, Some(2));
    approx(report.translators[0].iso_us, 461.313);
    assert_eq!(report.translators[0].devices, vec!["1-1.2".to_string()]);
    assert_eq!(report.translators[1].port, Some(4));
    approx(report.translators[1].int_us, 22.813);
    assert_eq!(report.translators[1].devices, vec!["1-1.4".to_string()]);

    // The contributor on the uplink is the payload bound with its caveat.
    let up = hub.contributors.iter().find(|c| c.device == "1-1.2").unwrap();
    assert_eq!(up.basis, Basis::PayloadOnly);
    approx(up.us, 9.7);
    assert!(up.note.as_deref().unwrap().contains("split"));
}

#[test]
fn moving_to_a_vacant_direct_root_port_works() {
    // Real reproduction: `isols explain 1-1.3 --if-moved-to 1-3` used to
    // fail with "'usb1' does not reach a root-hub path".
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device(
            "1-1.3",
            Some("FiiO E10"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
    ]);
    let after = moved(&s, "1-1.3", "1-3").expect("vacant root port is a valid target");
    assert!(after.devices.contains_key("1-3"));
    assert!(after.devices.contains_key("usb1"));
    let ls = links(&after);
    let fiio = find(&ls, "1-3");
    assert_eq!(fiio.parent.as_deref(), Some("usb1"));
    assert_eq!(fiio.depth, 1);
    approx(fiio.iso_modeled_us, 461.313);
    assert_eq!(fiio.translator, None);

    // Same for a second device leaving a hub for another root port.
    let s2 = host();
    let after2 = moved(&s2, "1-1.4", "1-4").expect("root port 4 is vacant");
    let ls2 = links(&after2);
    let bt = find(&ls2, "1-4");
    approx(bt.int_modeled_us, 22.813);
    assert_eq!(bt.translator, None);
}

#[test]
fn single_tt_shares_one_translator_across_ports() {
    let mut s = host();
    s.devices.get_mut("1-1").unwrap().tt = Some(TtMode::Single);
    let after = moved(&s, "1-3", "1-1.2").expect("move is valid");
    let ls = links(&after);
    assert_eq!(find(&ls, "1-1.2").translator, Some(TtKey { hub: "1-1".into(), port: None }));
    assert_eq!(find(&ls, "1-1.4").translator, Some(TtKey { hub: "1-1".into(), port: None }));
    let report = find(&ls, "1-1").tt.as_ref().expect("report");
    assert_eq!(report.mode, HubTt::Single);
    assert_eq!(report.translators.len(), 1);
    assert_eq!(report.translators[0].port, None);
    approx(report.translators[0].iso_us, 461.313);
    approx(report.translators[0].int_us, 22.813);
    assert_eq!(report.translators[0].devices, vec!["1-1.2".to_string(), "1-1.4".to_string()]);
}

#[test]
fn unknown_tt_mode_groups_conservatively() {
    let mut s = host();
    s.devices.get_mut("1-1").unwrap().tt = None;
    let after = moved(&s, "1-3", "1-1.2").expect("move is valid");
    let ls = links(&after);
    let report = find(&ls, "1-1").tt.as_ref().expect("report");
    assert_eq!(report.mode, HubTt::Unknown);
    assert_eq!(report.translators.len(), 1);
    assert_eq!(report.translators[0].port, None);
    assert_eq!(report.translators[0].devices.len(), 2);
}

#[test]
fn nested_full_speed_hub_shares_the_boundary_port_translator() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        // Full-speed hub on port 1 of the multi-TT hub: its whole subtree
        // shares port 1's translator.
        Device {
            complete: false,
            ..device(
                "1-1.1",
                Some("FS Hub"),
                Some(12.0),
                Some(3),
                None,
                vec![endpoint(0x81, Kind::Interrupt, Some(1), Some(255_000), 1, 0)],
            )
        },
        device(
            "1-1.1.2",
            Some("WEILIANG DAC"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
        Device {
            complete: false,
            ..device(
                "1-1.1.3",
                Some("Glitchy"),
                Some(12.0),
                None,
                None,
                vec![endpoint(0x01, Kind::Isochronous, None, None, 0, 0)],
            )
        },
    ]);
    let ls = links(&s);

    let dac = find(&ls, "1-1.1.2");
    approx(dac.iso_modeled_us, 461.313);
    assert_eq!(
        dac.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(1)
        })
    );

    let fs_hub = find(&ls, "1-1.1");
    // The DAC's full-speed wire time repeats on the FS hub's segment, and
    // the hub itself is translated at port 1.
    approx(fs_hub.iso_modeled_us, 461.313);
    approx(fs_hub.int_modeled_us, 11.117 / 255.0);
    assert_eq!(
        fs_hub.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(1)
        })
    );
    assert!(!fs_hub.complete);
    assert!(fs_hub.is_hub);
    assert_eq!(fs_hub.hub_tt, None);

    let hub = find(&ls, "1-1");
    approx(hub.iso_payload_us, 9.7);
    // Hub status endpoint: 1 B every 255 ms → per-frame average.
    approx(hub.int_payload_us, 8.0 / 480.0 / 255.0);
    // The unreadable endpoint is counted, never zeroed, up the chain.
    assert_eq!(hub.iso_unknown, 1);
    // Incomplete accounts propagate even without known endpoints... the
    // FS hub itself is incomplete here and has an endpoint; the dedicated
    // endpoint-less case is covered separately.
    assert!(hub.includes_incomplete);
    let report = hub.tt.as_ref().expect("report");
    assert_eq!(report.translators.len(), 1);
    assert_eq!(report.translators[0].port, Some(1));
    approx(report.translators[0].iso_us, 461.313);
    assert_eq!(
        report.translators[0].devices,
        vec!["1-1.1".to_string(), "1-1.1.2".to_string(), "1-1.1.3".to_string()]
    );
    // Unknown demand routes through the translator too, counted not zeroed.
    assert_eq!(report.translators[0].iso_unknown, 1);
    assert_eq!(find(&ls, "1-1.1.3").iso_unknown, 1);
    assert!(find(&ls, "1-1.1.3").includes_incomplete);
}

#[test]
fn incomplete_accounts_propagate_without_known_endpoints() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        Device {
            complete: false,
            ..device("1-1.2", Some("Ghost"), Some(12.0), None, None, Vec::new())
        },
    ]);
    let ls = links(&s);
    let ghost = find(&ls, "1-1.2");
    assert!(ghost.contributors.is_empty());
    assert!(!ghost.complete);
    assert!(ghost.includes_incomplete);
    assert!(find(&ls, "1-1").includes_incomplete);
}

#[test]
fn zero_bandwidth_alternates_contribute_exactly_nothing() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        // Live adapter with an active zero-bandwidth alternate: two
        // zero-payload ISO endpoints.
        device(
            "1-1.1",
            Some("USB audio adapter"),
            Some(12.0),
            None,
            None,
            vec![
                endpoint(0x01, Kind::Isochronous, Some(0), Some(1_000), 0, 0),
                endpoint(0x82, Kind::Isochronous, Some(0), Some(1_000), 0, 0),
            ],
        ),
        // Same situation straight on a root port.
        device(
            "1-2",
            Some("Idle headset"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(0), None, 0, 0)],
        ),
    ]);
    let ls = links(&s);

    let adapter = find(&ls, "1-1.1");
    approx(adapter.iso_modeled_us, 0.0);
    approx(adapter.iso_payload_us, 0.0);
    assert_eq!(adapter.iso_unknown, 0);
    assert_eq!(adapter.total_periodic_us(), 0.0);
    assert_eq!(adapter.contributors.len(), 2);
    for c in &adapter.contributors {
        assert_eq!(c.basis, Basis::Modeled);
        approx(c.us, 0.0);
        assert!(c.note.as_deref().unwrap().contains("zero-bandwidth"));
    }
    // Known zero also clears the translated path: modeled basis, no unknown.
    assert_eq!(
        adapter.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(1)
        })
    );

    let hub = find(&ls, "1-1");
    approx(hub.iso_payload_us, 0.0);
    approx(hub.iso_modeled_us, 0.0);
    assert_eq!(hub.iso_unknown, 0);
    approx(hub.total_periodic_us(), 0.0);
    let report = hub.tt.as_ref().expect("report");
    approx(report.translators[0].iso_us, 0.0);
    assert_eq!(report.translators[0].iso_unknown, 0);
    assert_eq!(report.translators[0].devices, vec!["1-1.1".to_string()]);

    // Even without an interval, known zero payload is zero demand.
    let headset = find(&ls, "1-2");
    approx(headset.iso_modeled_us, 0.0);
    assert_eq!(headset.iso_unknown, 0);
    assert_eq!(headset.contributors[0].basis, Basis::Modeled);
}

#[test]
fn unknown_payload_is_never_the_base_packet_size() {
    // The provider sets bytes: None when the HS/SS descriptor is unknown:
    // demand is unknown, not the base packet standing in for it.
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device(
            "1-2",
            Some("Sketched HS audio"),
            Some(480.0),
            None,
            None,
            vec![endpoint(0x82, Kind::Isochronous, None, Some(125), 1_024, 3)],
        ),
    ]);
    let ls = links(&s);
    let dev = find(&ls, "1-2");
    assert_eq!(dev.iso_unknown, 1);
    approx(dev.iso_modeled_us, 0.0);
    approx(dev.iso_payload_us, 0.0);
    assert_eq!(dev.contributors[0].basis, Basis::Unknown);
    assert_eq!(dev.contributors[0].transactions, 3);
}

#[test]
fn high_speed_native_mult_is_modeled_per_transaction() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device(
            "1-2",
            Some("HS audio"),
            Some(480.0),
            None,
            None,
            vec![endpoint(0x82, Kind::Isochronous, Some(3_072), Some(125), 1_024, 3)],
        ),
    ]);
    let ls = links(&s);
    // 3 transactions of hs_iso(1024 B) = 3 * 20,551 ns per 125 µs interval.
    let hs = find(&ls, "1-2");
    approx(hs.iso_modeled_us, 3.0 * 20_551.0 / 125.0);
    assert_eq!(hs.periodic_budget_us_per_frame, Some(800.0));
    approx(hs.iso_pct_of_periodic.expect("budget"), 493.224 / 8.0);
    assert_eq!(hs.contributors[0].transactions, 3);
}

#[test]
fn super_speed_gets_payload_bounds_and_unknown_allowance() {
    let s = snapshot(vec![
        root_hub(2, 2, 5_000.0, XHCI),
        device(
            "2-1",
            Some("SS webcam"),
            Some(5_000.0),
            None,
            None,
            vec![endpoint(0x82, Kind::Isochronous, Some(3_072), Some(125), 1_024, 0)],
        ),
    ]);
    let ls = links(&s);
    assert!(ls.iter().all(|l| l.path != "usb2"), "no root-hub link");
    let cam = find(&ls, "2-1");
    approx(cam.iso_payload_us, 3_072.0 * 8.0 / 5_000.0 * 8.0);
    approx(cam.iso_modeled_us, 0.0);
    assert_eq!(cam.periodic_budget_us_per_frame, None);
    assert_eq!(cam.iso_pct_of_periodic, None);
    assert_eq!(cam.contributors[0].basis, Basis::PayloadOnly);
    assert!(cam.contributors[0].note.as_deref().unwrap().contains("lower bound"));
}

#[test]
fn super_speed_hubs_have_no_transaction_translator() {
    let s = snapshot(vec![
        root_hub(2, 4, 5_000.0, XHCI),
        // Advertised multi-TT on an SS hub is irrelevant: SS hubs have no
        // external TT in this model.
        device("2-1", Some("SS Hub"), Some(5_000.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device(
            "2-1.2",
            Some("FS DAC"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
    ]);
    let ls = links(&s);
    let hub = find(&ls, "2-1");
    assert!(hub.is_hub);
    assert_eq!(hub.hub_tt, None);
    assert_eq!(hub.tt, None);
    let dac = find(&ls, "2-1.2");
    assert_eq!(dac.translator, None);
    approx(dac.iso_modeled_us, 461.313);
    // Above the SS hub the commitment is a payload bound with no model:
    // 582 B every 1 ms at 5 Gb/s is 0.9312 µs per frame.
    approx(hub.iso_payload_us, 4_656.0 / 5_000.0);
    let up = hub.contributors.iter().find(|c| c.device == "2-1.2").unwrap();
    assert_eq!(up.basis, Basis::PayloadOnly);
    assert!(up.note.as_deref().unwrap().contains("SuperSpeed"));
}

#[test]
fn low_speed_interrupt_is_modeled_and_stops_at_the_root_boundary() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device(
            "1-5",
            Some("Mouse"),
            Some(1.5),
            None,
            None,
            vec![endpoint(0x81, Kind::Interrupt, Some(8), Some(8_000), 8, 0)],
        ),
    ]);
    let ls = links(&s);
    assert!(ls.iter().all(|l| l.path != "usb1"));
    let mouse = find(&ls, "1-5");
    approx(mouse.int_modeled_us, 117.897 / 8.0);
    assert_eq!(mouse.translator, None);
    assert_eq!(mouse.parent.as_deref(), Some("usb1"));
}

#[test]
fn low_speed_behind_a_full_speed_hub_resolves_to_the_hs_boundary() {
    // LS mouse under a FS hub under a HS multi-TT hub: the translator is
    // the HS hub's port 1, not the FS hub, and the FS segment between
    // them is not labeled a split.
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Generic USB Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device("1-1.1", Some("FS Hub"), Some(12.0), Some(3), None, Vec::new()),
        device(
            "1-1.1.2",
            Some("Mouse"),
            Some(1.5),
            None,
            None,
            vec![endpoint(0x81, Kind::Interrupt, Some(8), Some(8_000), 8, 0)],
        ),
    ]);
    let ls = links(&s);
    let mouse = find(&ls, "1-1.1.2");
    approx(mouse.int_modeled_us, 117.897 / 8.0);
    assert_eq!(
        mouse.translator,
        Some(TtKey {
            hub: "1-1".into(),
            port: Some(1)
        })
    );

    // The FS hub's segment carries a payload bound that is not a split.
    let fs_hub = find(&ls, "1-1.1");
    approx(fs_hub.int_payload_us, 64.0 / 12.0 / 8.0);
    let note = fs_hub.contributors[0].note.as_deref().expect("noted");
    assert!(note.contains("full-speed segment"), "{note}");
    assert!(!note.contains("split"), "{note}");

    // The HS uplink above it is the split segment.
    let hub = find(&ls, "1-1");
    approx(hub.int_payload_us, 64.0 / 480.0 / 8.0);
    let up = hub.contributors.iter().find(|c| c.device == "1-1.1.2").unwrap();
    assert!(up.note.as_deref().unwrap().contains("split"));
    let report = hub.tt.as_ref().expect("report");
    approx(report.translators[0].int_us, 117.897 / 8.0);
    assert_eq!(report.translators[0].devices, vec!["1-1.1.2".to_string()]);
}

#[test]
fn move_validations_report_actionable_reasons() {
    let s = host();
    let cases = [
        ("9-9", "1-1.2", "no device at '9-9'"),
        ("usb1", "1-1.2", "root hub"),
        ("1-3", "1-3", "already"),
        ("1-3", "usb1", "names a root hub"),
        ("1-3", "1-1.4", "occupied"),
        ("1-3", "1-1.9", "outside hub '1-1'"),
        ("1-3", "1-1.0", "not a valid port path"),
        ("1-3", "1-1:1.0", "not a valid port path"),
        ("1-3", "9-1.2", "target parent '9-1'"),
        ("1-3", "1-9.1", "target parent '1-9'"),
    ];
    for (from, to, expect) in cases {
        let err = moved(&s, from, to).expect_err("should be rejected");
        assert!(err.contains(expect), "moving {from} to {to}: {err}");
    }
}

#[test]
fn legacy_devices_cannot_move_onto_a_super_speed_bus() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        root_hub(2, 4, 5_000.0, XHCI),
        device(
            "1-3",
            Some("FiiO E10"),
            Some(12.0),
            None,
            None,
            vec![endpoint(0x01, Kind::Isochronous, Some(582), Some(1_000), 582, 0)],
        ),
        device("2-1", Some("SS Hub"), Some(5_000.0), Some(4), None, Vec::new()),
    ]);
    let err = moved(&s, "1-3", "2-1.3").expect_err("legacy onto SS bus rejected");
    assert!(err.contains("SuperSpeed"), "{err}");
    // A SuperSpeed leaf keeps its settings on the same bus.
    let s2 = snapshot(vec![
        root_hub(2, 4, 5_000.0, XHCI),
        device("2-1", Some("SS Hub"), Some(5_000.0), Some(4), None, Vec::new()),
        device(
            "2-1.2",
            Some("SS webcam"),
            Some(5_000.0),
            None,
            None,
            vec![endpoint(0x82, Kind::Isochronous, Some(3_072), Some(125), 1_024, 0)],
        ),
    ]);
    assert!(moved(&s2, "2-1.2", "2-1.3").is_ok());
}

#[test]
fn a_hub_with_devices_beneath_it_cannot_move() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device("1-1.2", Some("DAC"), Some(12.0), None, None, Vec::new()),
    ]);
    let err = moved(&s, "1-1", "1-3").expect_err("hub moves rejected");
    assert!(err.contains("devices sit beneath"), "{err}");
    // An empty hub is a leaf and can move.
    let s2 = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
    ]);
    assert!(moved(&s2, "1-1", "1-3").is_ok());
}

#[test]
fn a_slower_target_link_would_change_the_device_settings() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("FS Hub"), Some(12.0), Some(3), None, Vec::new()),
        device("1-2", Some("HS DAC"), Some(480.0), None, None, Vec::new()),
    ]);
    let err = moved(&s, "1-2", "1-1.1").expect_err("renegotiation rejected");
    assert!(err.contains("cannot sustain"), "{err}");
    // Full speed behind high speed keeps its settings.
    let s2 = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        device("1-1", Some("Hub"), Some(480.0), Some(4), Some(TtMode::Multi), Vec::new()),
        device("1-2", Some("FS DAC"), Some(12.0), None, None, Vec::new()),
    ]);
    assert!(moved(&s2, "1-2", "1-1.1").is_ok());
}

#[test]
fn moving_across_buses_refreshes_the_controller() {
    let s = snapshot(vec![
        root_hub(1, 6, 480.0, EHCI),
        root_hub(2, 2, 480.0, EHCI2),
        device("1-3", Some("FiiO E10"), Some(12.0), None, None, Vec::new()),
    ]);
    let after = moved(&s, "1-3", "2-1").expect("cross-bus move allowed");
    let dev = after.devices.get("2-1").unwrap();
    assert_eq!(dev.controller.as_deref(), Some(EHCI2));
    let ls = links(&after);
    assert_eq!(find(&ls, "2-1").controller.as_deref(), Some(EHCI2));
    assert_eq!(find(&ls, "2-1").parent.as_deref(), Some("usb2"));
}

#[test]
fn public_types_are_serializable_and_cloneable() {
    fn assert_serialize<T: serde::Serialize>() {}
    fn assert_clone<T: Clone>() {}
    assert_serialize::<Link>();
    assert_serialize::<Snapshot>();
    assert_clone::<Link>();
    assert_clone::<Snapshot>();
    let s = host();
    let ls = links(&s);
    let copy = ls.clone();
    assert_eq!(copy, ls);
}
