//! Public CLI topology and transaction translator rendering against synthetic sysfs.
use serde_json::Value;
use std::{
    fs,
    os::unix::{fs::symlink, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

struct Sysfs(PathBuf);

impl Drop for Sysfs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn attrs(dir: &Path, attrs: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (key, value) in attrs {
        fs::write(dir.join(key), value).unwrap();
    }
}

fn device(dir: &Path, product: &str, speed: &str, ports: &str, interfaces: &str) {
    attrs(
        dir,
        &[
            ("product", product),
            ("speed", speed),
            ("maxchild", ports),
            ("bConfigurationValue", "1"),
            ("bNumInterfaces", interfaces),
        ],
    );
}

fn endpoint(interface: &Path, address: &str, kind: &str, packet: &str, interval: &str) {
    attrs(
        &interface.join(format!("ep_{address}")),
        &[
            ("bEndpointAddress", address),
            ("bmAttributes", kind),
            ("wMaxPacketSize", packet),
            ("bInterval", interval),
        ],
    );
}

impl Sysfs {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-bus").join(format!(
            "tree-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("devices")).unwrap();
        Self(root)
    }

    fn root_hub(&self, path: &str, parent: Option<&str>, speed: &str) {
        let index = self.0.join("devices").join(path);
        if let Some(parent) = parent {
            let real = Path::new("..").join(parent).join(path);
            device(&self.0.join("devices").join(&real), "Root hub", speed, "12", "0");
            symlink(real, index).unwrap();
        } else {
            device(&index, "Root hub", speed, "12", "0");
        }
    }

    fn hub(&self, path: &str, product: &str, speed: &str, protocol: &str) {
        let index = self.0.join("devices");
        device(&index.join(path), product, speed, "12", "1");
        attrs(&index.join(path), &[("bDeviceProtocol", protocol)]);
        attrs(
            &index.join(format!("{path}:1.0")),
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", if protocol == "02" { "1" } else { "0" }),
                ("bInterfaceClass", "09"),
                ("bInterfaceProtocol", protocol),
                ("bNumEndpoints", "00"),
            ],
        );
    }

    fn audio(&self, path: &str, packet: &str) {
        let index = self.0.join("devices");
        device(&index.join(path), "Example DAC", "12", "0", "1");
        let interface = index.join(format!("{path}:1.0"));
        attrs(
            &interface,
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", "2"),
                ("bInterfaceClass", "01"),
                ("bNumEndpoints", "01"),
            ],
        );
        endpoint(&interface, "01", "09", packet, "01");
    }

    fn peripheral(&self, path: &str, product: &str, endpoints: &[(&str, &str, &str, &str)]) {
        let index = self.0.join("devices");
        device(&index.join(path), product, "12", "0", "1");
        let interface = index.join(format!("{path}:1.0"));
        attrs(
            &interface,
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", "0"),
                ("bNumEndpoints", &format!("{:02x}", endpoints.len())),
            ],
        );
        for (address, kind, packet, interval) in endpoints {
            endpoint(&interface, address, kind, packet, interval);
        }
    }

    fn root_hub_status(&self, bus: &str) {
        let index = self.0.join("devices");
        attrs(&index.join(format!("usb{bus}")), &[("bNumInterfaces", "1")]);
        let interface = index.join(format!("{bus}-0:1.0"));
        attrs(
            &interface,
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", "0"),
                ("bInterfaceClass", "09"),
                ("bNumEndpoints", "01"),
            ],
        );
        endpoint(&interface, "81", "03", "0002", "0c");
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_isols"));
        cmd.arg("--sysfs").arg(self.0.join("devices"));
        cmd
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }

    fn rows(&self, args: &[&str]) -> Vec<Value> {
        self.run(args)
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                assert_eq!(row["schema"], 1);
                row
            })
            .collect()
    }

    fn topology() -> Self {
        let s = Self::new();
        s.root_hub("usb10", Some("pci/0000:02:00.0"), "5000");
        s.root_hub("usb2", Some("pci/0000:02:00.0"), "480");
        s.hub("2-2", "Multi-TT hub", "480", "02");
        s.hub("2-2.2", "Full-speed hub", "12", "00");
        s.audio("2-2.2.1", "0126");
        s.audio("2-2.2.2", "0060");
        s.audio("2-2.10", "0080");
        s.hub("2-3", "Single-TT hub", "480", "01");
        s.audio("2-3.1", "0080");
        s.audio("2-3.2", "0080");
        s.audio("2-10", "0246");
        s
    }
}

#[test]
fn human_defaults_to_a_grouped_numeric_tree_without_a_tty() {
    let sys = Sysfs::topology();
    let tree = sys.run(&[]);
    assert_eq!(tree, sys.run(&["tree"]));
    assert_eq!(
        tree.lines().filter(|line| line.starts_with("Controller ")).collect::<Vec<_>>(),
        ["Controller 0000:02:00.0"]
    );
    let labels = tree
        .lines()
        .filter_map(|line| {
            line.split_once(" → ")
                .and_then(|(port, label)| label.split_whitespace().next().map(|path| (port, path)))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        [
            ("    Root port 2", "2-2"),
            ("      Hub port 2", "2-2.2"),
            ("        Hub port 1", "2-2.2.1"),
            ("        Hub port 2", "2-2.2.2"),
            ("      Hub port 10", "2-2.10"),
            ("    Root port 3", "2-3"),
            ("      Hub port 1", "2-3.1"),
            ("      Hub port 2", "2-3.2"),
            ("    Root port 10", "2-10"),
        ],
    );
    assert!(tree.find("  Root hub usb2").unwrap() < tree.find("  Root hub usb10").unwrap());
}

#[test]
fn flat_and_missing_root_hubs_have_separate_unknown_controllers() {
    let sys = Sysfs::new();
    sys.root_hub("usb11", None, "480");
    sys.root_hub("usb3", None, "480");
    sys.audio("9-1.2", "0080");
    let rows = sys.rows(&["tree", "--format", "jsonl"]);
    let controllers = rows
        .iter()
        .filter(|row| row["type"] == "controller")
        .map(|row| &row["data"])
        .collect::<Vec<_>>();
    assert_eq!(controllers.len(), 3, "{controllers:?}");
    for (row, root) in controllers.iter().zip(["usb3", "usb9", "usb11"]) {
        assert!(row["id"].is_null());
        assert_eq!(row["root_hubs"], serde_json::json!([root]));
    }
    let missing = rows.iter().find(|row| row["type"] == "port" && row["data"]["path"] == "9-1").unwrap();
    assert_eq!(missing["data"]["parent"], "usb9");
    assert!(missing["data"]["device"].is_null());
    assert!(missing["data"]["link"].is_null());
    let child = rows.iter().find(|row| row["type"] == "port" && row["data"]["path"] == "9-1.2").unwrap();
    assert_eq!(child["data"]["parent"], "9-1");
}

#[test]
fn matching_controller_names_do_not_merge_distinct_sysfs_parents() {
    let sys = Sysfs::new();
    sys.root_hub("usb1", Some("platform-a/alias"), "480");
    sys.root_hub("usb2", Some("platform-b/alias"), "480");
    let rows = sys.rows(&["tree", "--format", "jsonl"]);
    let controllers = rows
        .iter()
        .filter(|row| row["type"] == "controller")
        .map(|row| &row["data"])
        .collect::<Vec<_>>();
    assert_eq!(controllers.len(), 2);
    assert_eq!(controllers[0]["name"], controllers[1]["name"]);
    assert_ne!(controllers[0]["id"], controllers[1]["id"]);
}

#[test]
fn explicit_tree_jsonl_has_routes_and_default_jsonl_still_reports_links() {
    let sys = Sysfs::topology();
    let links = sys.rows(&["--format", "jsonl"]);
    assert_eq!(links, sys.rows(&["links", "--format", "jsonl"]));
    assert!(links.iter().any(|row| row["type"] == "link"));
    let tree = sys.rows(&["tree", "--format", "jsonl"]);
    assert_eq!(tree[0]["type"], "controller");
    assert_eq!(tree[0]["data"]["root_hubs"], serde_json::json!(["usb2", "usb10"]));
    assert_eq!(tree[1]["type"], "root_hub");
    assert_eq!(tree[1]["data"]["controller"], tree[0]["data"]["id"]);
    let row = tree.iter().find(|row| row["type"] == "port" && row["data"]["path"] == "2-2.2.1").unwrap();
    assert_eq!(row["data"]["parent"], "2-2.2");
    assert_eq!(row["data"]["root_hub"], "usb2");
    assert_eq!(row["data"]["number"], 1);
    let link = links.iter().find(|link| link["type"] == "link" && link["data"]["path"] == "2-2.2.1").unwrap();
    assert_eq!(row["data"]["link"], link["data"]);
}

#[test]
fn nested_slow_devices_share_the_boundary_port_but_not_other_multi_tt_ports() {
    let sys = Sysfs::topology();
    let tree = sys.run(&[]);
    let port_line = |path: &str| tree.lines().find(|line| line.contains(&format!("→ {path}  "))).unwrap();
    let uplink = port_line("2-2");
    assert!(uplink.contains("TT per port"), "{uplink}");
    assert!(
        uplink.contains("shared uplink · ISO OUT 0.86% payload-only lower bound · split timing unknown"),
        "{uplink}"
    );
    assert!(port_line("2-2.2").contains("TT 2-2 port 2"));
    assert!(port_line("2-2.2.1").contains("TT 2-2 port 2"));
    assert!(port_line("2-2.2.2").contains("TT 2-2 port 2"));
    assert!(port_line("2-2.10").contains("TT 2-2 port 10"));
    assert!(port_line("2-3.1").contains("TT 2-3 shared"));
    assert!(port_line("2-3.2").contains("TT 2-3 shared"));
    assert!(tree.contains("TT slow-side avg: shared "));
    assert!(!port_line("2-10").contains("TT"));

    let rows = sys.rows(&["tree", "--format", "jsonl"]);
    let link = |path: &str| &rows.iter().find(|row| row["type"] == "port" && row["data"]["path"] == path).unwrap()["data"]["link"];
    let translators = link("2-2")["tt"]["translators"].as_array().unwrap();
    assert_eq!(translators.iter().map(|tt| tt["port"].as_u64().unwrap()).collect::<Vec<_>>(), [2, 10]);
    assert!(translators[0]["devices"].as_array().unwrap().contains(&Value::from("2-2.2.1")));
    assert!(translators[0]["devices"].as_array().unwrap().contains(&Value::from("2-2.2.2")));
    let slow = link("2-2.2")["iso_modeled_us"].as_f64().unwrap();
    let fast = link("2-2")["iso_payload_us"].as_f64().unwrap();
    assert!(slow > 300.0 && fast < 10.0, "slow {slow}, fast {fast}");
    let independent = link("2-10")["iso_modeled_us"].as_f64().unwrap();
    assert!((450.0..470.0).contains(&independent));
    assert!(link("2-10")["translator"].is_null());
}

fn port<'a>(rows: &'a [Value], path: &str) -> &'a Value {
    &rows.iter().find(|row| row["type"] == "port" && row["data"]["path"] == path).unwrap()["data"]
}

fn demand<'a>(tree: &'a str, path: &str) -> &'a str {
    tree.lines()
        .find(|line| line.contains(&format!("→ {path}  ")))
        .unwrap()
        .split_once(" · ")
        .unwrap()
        .1
}

#[test]
fn link_models_bounds_and_unknowns_follow_their_endpoint_directions() {
    let sys = Sysfs::new();
    sys.root_hub("usb2", None, "480");
    sys.hub("2-1", "Single-TT hub", "480", "01");
    sys.peripheral(
        "2-1.1",
        "Mixed directions",
        &[
            ("81", "09", "0080", "01"),
            ("01", "09", "0040", "01"),
            ("82", "03", "0008", "02"),
            ("02", "03", "0020", "01"),
            ("83", "02", "0040", "00"),
            ("03", "02", "0040", "00"),
        ],
    );
    sys.peripheral("2-1.2", "Unknown OUT interval", &[("02", "03", "0008", "00")]);
    sys.peripheral("2-1.3", "High-speed ISO", &[("81", "09", "0080", "04")]);
    attrs(&sys.0.join("devices/2-1.3"), &[("speed", "480")]);
    // Linux masks high-bandwidth transaction bits in ep_*/wMaxPacketSize;
    // supply the selected binary descriptor to establish one transaction.
    fs::write(
        sys.0.join("devices/2-1.3/descriptors"),
        [9, 2, 25, 0, 1, 1, 0, 128, 0, 9, 4, 0, 0, 1, 1, 0, 0, 0, 7, 5, 0x81, 9, 128, 0, 4],
    )
    .unwrap();

    let tree = sys.run(&["tree"]);
    assert_eq!(
        demand(&tree, "2-1.1"),
        "ISO IN avg 10.83% modeled | ISO OUT avg 5.74% modeled | INT IN avg 0.83% modeled | INT OUT avg 3.53% modeled | BULK IN 1 endpoint | BULK OUT 1 endpoint · TT 2-1 shared"
    );
    assert_eq!(demand(&tree, "2-1.2"), "INT OUT average unknown · incomplete demand · TT 2-1 shared");
    assert_eq!(
        demand(&tree, "2-1"),
        concat!(
            "shared uplink · ISO IN avg 0.31% modeled · 0.21% payload-only lower bound · split timing unknown",
            " | ISO OUT 0.11% payload-only lower bound · split timing unknown",
            " | INT IN 0.01% payload-only lower bound · split timing unknown",
            " | INT OUT 0.05% payload-only lower bound · additional demand unknown · split timing unknown",
            " | BULK IN 1 endpoint | BULK OUT 1 endpoint · incomplete demand",
        )
    );
}

#[test]
fn bulk_only_reports_routed_endpoint_counts_and_filters_out_periodic_demand() {
    let sys = Sysfs::new();
    sys.root_hub("usb2", None, "480");
    sys.hub("2-1", "Single-TT hub", "480", "01");
    sys.hub("2-1.1", "Full-speed hub", "12", "00");
    sys.peripheral(
        "2-1.1.2",
        "Bulk peripheral",
        &[("81", "02", "0040", "00"), ("82", "02", "0040", "00"), ("01", "02", "0020", "00")],
    );
    sys.peripheral("2-1.1.3", "Bulk OUT peripheral", &[("01", "02", "0040", "00")]);
    sys.audio("2-1.2", "0060");

    let tree = sys.run(&["tree"]);
    assert_eq!(demand(&tree, "2-1.1.2"), "BULK IN 2 endpoints | BULK OUT 1 endpoint · TT 2-1 shared");
    assert_eq!(demand(&tree, "2-1.1.3"), "BULK OUT 1 endpoint · TT 2-1 shared");
    assert_eq!(demand(&tree, "2-1.1"), "BULK IN 2 endpoints | BULK OUT 2 endpoints · TT 2-1 shared");

    let tree = sys.run(&["tree", "--only", "bulk"]);
    assert!(tree.contains("BULK endpoint counts (utilization unknown)"), "{tree}");
    assert_eq!(demand(&tree, "2-1"), "BULK IN 2 endpoints | BULK OUT 2 endpoints");
    assert!(
        !tree.contains("→ 2-1.2  ") && !tree.contains("TT slow-side avg:") && !tree.contains('%'),
        "{tree}"
    );

    let all = sys.rows(&["tree", "--format", "jsonl"]);
    let selected = sys.rows(&["tree", "--only", "bulk", "--format", "jsonl"]);
    let paths = selected
        .iter()
        .filter(|row| row["type"] == "port")
        .map(|row| row["data"]["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["2-1", "2-1.1", "2-1.1.2", "2-1.1.3"]);
    for path in paths {
        let link = &port(&selected, path)["link"];
        assert_eq!(link["bulk_endpoints"], port(&all, path)["link"]["bulk_endpoints"]);
        assert_eq!(link["contributors"], serde_json::json!([]));
        assert!(link["tt"].is_null());
    }
    let endpoints = port(&selected, "2-1")["link"]["bulk_endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 4);
    assert!(
        endpoints
            .iter()
            .any(|ep| ep["device"] == "2-1.1.2" && ep["address"] == 1 && ep["packet_bytes"] == 32)
    );
    let alias = sys.command().arg0("isols-tree").args(["--only", "bulk"]).output().unwrap();
    assert!(alias.status.success(), "{}", String::from_utf8_lossy(&alias.stderr));
    assert_eq!(alias.stdout, tree.as_bytes());
}

#[test]
fn selecting_one_kind_recalculates_mixed_links_and_shared_tt_demand() {
    let sys = Sysfs::new();
    sys.root_hub("usb2", Some("pci/0000:02:00.0"), "480");
    sys.root_hub("usb10", Some("pci/0000:02:00.0"), "12");
    sys.root_hub_status("10");
    sys.hub("2-2", "Single-TT hub", "480", "01");
    sys.hub("2-2.1", "Full-speed hub", "12", "00");
    sys.peripheral("2-2.1.1", "Mixed device", &[("01", "09", "0126", "01"), ("81", "03", "0020", "02")]);
    sys.audio("2-2.2", "0060");
    sys.peripheral("2-2.3", "Interrupt only", &[("81", "03", "0008", "01")]);
    sys.peripheral("2-2.4", "Bulk only", &[("81", "02", "0040", "00")]);

    let all = sys.rows(&["tree", "--format", "jsonl"]);
    let bulk = &port(&all, "2-2.4")["link"];
    assert_eq!(bulk["estimated_us_per_ms"].as_f64(), Some(0.0));
    assert_eq!(bulk["contributors"], serde_json::json!([]));
    let root = all.iter().find(|row| row["type"] == "root_hub" && row["data"]["path"] == "usb10").unwrap();
    assert_eq!(root["data"]["device"]["endpoints"][0]["kind"], "interrupt");
    let human = sys.run(&[]);
    let mixed = human.lines().find(|line| line.contains("→ 2-2.1.1  ")).unwrap();
    assert!(mixed.contains("ISO OUT avg ") && mixed.contains(" | INT IN avg "), "{mixed}");
    assert_eq!(demand(&human, "2-2.4"), "BULK IN 1 endpoint · TT 2-2 shared");
    let tt = human.lines().find(|line| line.contains("TT slow-side avg:")).unwrap();
    assert!(tt.contains("shared ISO ") && tt.contains(" | INT "), "{tt}");

    for (kind, other, label, other_path, path) in [("iso", "int", "isochronous", "2-2.3", "2-2.2"), ("int", "iso", "interrupt", "2-2.2", "2-2.3")] {
        let selected = sys.rows(&["tree", "--only", kind, "--format", "jsonl"]);
        let paths = selected
            .iter()
            .filter(|row| row["type"] == "port")
            .map(|row| row["data"]["path"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["2-2", "2-2.1", "2-2.1.1", path]);
        assert_eq!(selected[0]["data"]["root_hubs"], serde_json::json!(["usb2"]));
        assert_eq!(selected[1]["data"]["controller"], selected[0]["data"]["id"]);

        let mixed = port(&selected, "2-2.1.1");
        let mixed_endpoints = mixed["device"]["endpoints"].as_array().unwrap();
        assert_eq!(mixed_endpoints.len(), 1);
        assert_eq!(mixed_endpoints[0]["kind"], label);
        for (edge, basis) in [("2-2", "payload"), ("2-2.1", "modeled"), ("2-2.1.1", "modeled")] {
            let link = &port(&selected, edge)["link"];
            let field = format!("{kind}_{basis}_us");
            assert!(link[&field].as_f64().unwrap() > 0.0);
            assert_eq!(link[&field], port(&all, edge)["link"][&field]);
            let other_field = format!("{other}_{basis}_us");
            assert!(port(&all, edge)["link"][&other_field].as_f64().unwrap() > 0.0);
            assert_eq!(link[&other_field].as_f64(), Some(0.0));
            let contributors = link["contributors"].as_array().unwrap();
            assert!(contributors.iter().all(|c| c["kind"] == label));
            assert_eq!(link["bulk_endpoints"], serde_json::json!([]));
        }

        let translator = &port(&selected, "2-2")["link"]["tt"]["translators"][0];
        let all_tt = &port(&all, "2-2")["link"]["tt"]["translators"][0];
        assert_eq!(translator["devices"], serde_json::json!(["2-2.1.1", path]));
        assert_eq!(translator[format!("{kind}_us")], all_tt[format!("{kind}_us")]);
        assert_eq!(translator[format!("{other}_us")].as_f64(), Some(0.0));

        let human = sys.run(&["tree", "--only", kind]);
        assert!(human.contains("→ 2-2.1.1  ") && human.contains(&format!("→ {path}  ")), "{human}");
        assert!(!human.contains(&format!("→ {other_path}  ")) && !human.contains("Bulk only"), "{human}");
        let mixed = demand(&human, "2-2.1.1");
        assert!(mixed.starts_with(if kind == "iso" { "ISO OUT avg " } else { "INT IN avg " }), "{mixed}");
        assert!(!mixed.contains(" | "), "{mixed}");
        let tt = human.lines().find(|line| line.contains("TT slow-side avg:")).unwrap();
        assert!(tt.contains(&format!("shared {} ", kind.to_ascii_uppercase())), "{tt}");
        assert!(!tt.contains(&other.to_ascii_uppercase()), "{tt}");
        let alias = sys.command().arg0("isols-tree").args(["--only", kind]).output().unwrap();
        assert!(alias.status.success(), "{}", String::from_utf8_lossy(&alias.stderr));
        assert_eq!(alias.stdout, human.as_bytes());
    }
}

#[test]
fn filtering_preserves_missing_ancestors_and_unknown_periodic_demand() {
    let sys = Sysfs::new();
    sys.root_hub("usb9", Some("pci/0000:02:00.0"), "480");
    sys.hub("9-1", "Single-TT hub", "480", "01");
    sys.peripheral("9-1.2.3", "Unknown interval", &[("81", "03", "0008", "00")]);
    device(&sys.0.join("devices/9-2"), "Unobserved interface", "12", "0", "1");

    for (kind, count) in [("iso", 0), ("int", 1), ("bulk", 0)] {
        let rows = sys.rows(&["tree", "--only", kind, "--format", "jsonl"]);
        let gap = port(&rows, "9-1.2");
        assert!(gap["device"].is_null() && gap["link"].is_null());
        assert_eq!(port(&rows, "9-1")["link"]["includes_incomplete"], true);
        let unknown = &port(&rows, "9-1.2.3")["link"];
        assert_eq!(unknown["int_unknown"], count);
        assert_eq!(unknown["complete"], false);
        assert!(unknown["estimated_us_per_ms"].is_null());
        let missing = &port(&rows, "9-2")["link"];
        assert!(missing["estimated_us_per_ms"].is_null());
        assert!(rows.iter().any(|row| row["type"] == "warning"));
    }
    let bulk = sys.run(&["tree", "--only", "bulk"]);
    assert!(
        bulk.lines().any(|line| line.ends_with("9-1.2 [not observed] · BULK endpoint count unknown")),
        "{bulk}"
    );
    assert_eq!(demand(&bulk, "9-1"), "BULK endpoint count unknown · incomplete demand");
}
