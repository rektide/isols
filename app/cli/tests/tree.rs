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

fn node_path(line: &str) -> Option<&str> {
    line.trim_start_matches([' ', '│', '├', '└', '─']).split_whitespace().next()
}

fn node_line<'a>(tree: &'a str, path: &str) -> Option<&'a str> {
    tree.lines().find(|line| node_path(line) == Some(path))
}

#[track_caller]
fn node<'a>(tree: &'a str, path: &str) -> &'a str {
    node_line(tree, path).unwrap_or_else(|| panic!("missing {path} in:\n{tree}"))
}

fn tt_badge(line: &str) -> Option<&str> {
    line.split_once("[TT ")?.1.split_once(']').map(|(badge, _)| badge)
}

fn demand(line: &str) -> &str {
    line.rsplit("  ")
        .map(|field| field.strip_prefix("uplink: ").unwrap_or(field))
        .find(|field| ["ISO ", "INT ", "BULK "].iter().any(|kind| field.starts_with(kind)))
        .unwrap_or("")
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
        .filter_map(node_path)
        .filter(|path| path.starts_with("usb") || path.starts_with("2-"))
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        ["usb2", "2-2", "2-2.2", "2-2.2.1", "2-2.2.2", "2-2.10", "2-3", "2-3.1", "2-3.2", "2-10", "usb10"],
    );
    let first = node(&tree, "2-2.2.1");
    let last = node(&tree, "2-2.2.2");
    assert!(first.split_once("2-2.2.1").unwrap().0.ends_with("├─ "), "{first}");
    assert!(last.split_once("2-2.2.2").unwrap().0.ends_with("└─ "), "{last}");
    assert!(first.contains('│') && last.contains('│'), "{tree}");
    assert!(first.contains("Example DAC") && first.contains("12M"), "{first}");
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
fn empty_root_and_rootless_pci_host_can_be_hidden_but_idle_device_stays() {
    let sys = Sysfs::new();
    sys.root_hub("usb1", Some("pci/active"), "480");
    sys.root_hub("usb2", Some("pci/active"), "5000");
    device(&sys.0.join("devices/1-1"), "Idle peripheral", "12", "0", "0");
    // Mount the same fixture at the conventional sysfs bus paths so the
    // inventory finds a second controller not reachable from any USB node.
    let usb = sys.0.join("bus/usb/devices");
    fs::create_dir_all(&usb).unwrap();
    for e in fs::read_dir(sys.0.join("devices")).unwrap().flatten() {
        symlink(e.path(), usb.join(e.file_name())).unwrap();
    }
    let pci = sys.0.join("bus/pci/devices");
    for (name, class) in [("rootless", "0x0c0330"), ("gadget", "0x0c03fe")] {
        attrs(&pci.join(name), &[("class", class), ("uevent", "PCI_ID=FFFE:FFFC\n")]);
    }
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_isols"))
            .arg("--sysfs")
            .arg(&usb)
            .arg("tree")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let all = run(&[]);
    assert!(
        all.contains("usb2  5G  [empty ports: 1,2,")
            && all.contains("usb1  480M  [empty ports: 2,3,")
            && all.lines().any(|l| l.starts_with("Controller rootless  ") && l.ends_with("[no root hubs]")),
        "{all}"
    );
    assert!(!all.contains("gadget"));
    let attached = run(&["--hide-empty"]);
    assert!(
        attached.contains("Idle peripheral") && !attached.contains("usb2") && !attached.contains("rootless") && !attached.contains("empty ports"),
        "{attached}"
    );
}

#[test]
fn root_rows_report_total_ports_and_controllers_report_pcie_links() {
    let sys = Sysfs::new();
    // Sibling logical roots (usb2, usb10) backed by one controller directory.
    sys.root_hub("usb2", Some("pci/0000:02:00.0"), "480");
    sys.root_hub("usb10", Some("pci/0000:02:00.0"), "5000");
    sys.audio("2-2", "0080");
    sys.peripheral("10-1", "Reader", &[("81", "03", "0008", "01")]);
    let pci_dir = sys.0.join("pci/0000:02:00.0");
    attrs(
        &pci_dir,
        &[
            ("uevent", "PCI_ID=1022:43ee\n"),
            ("current_link_speed", "8.0 GT/s PCIe\n"),
            ("current_link_width", "4\n"),
        ],
    );
    // One root reports a port total distinct from its single occupied port.
    fs::write(pci_dir.join("usb2/maxchild"), "10").unwrap();
    // An unidentified root with a single port, plus controllers whose PCIe
    // data is missing, unparseable, or laneless.
    sys.root_hub("usb3", None, "480");
    fs::write(sys.0.join("devices/usb3/maxchild"), "1").unwrap();
    sys.root_hub("usb20", Some("pci/0000:03:00.0"), "480");
    attrs(&sys.0.join("pci/0000:03:00.0"), &[("uevent", "PCI_ID=1022:43fd\n")]);
    fs::write(sys.0.join("pci/0000:03:00.0/usb20/maxchild"), "1").unwrap();
    sys.root_hub("usb30", Some("pci/0000:04:00.0"), "480");
    attrs(
        &sys.0.join("pci/0000:04:00.0"),
        &[("uevent", "PCI_ID=1022:43f8\n"), ("current_link_speed", "PCIe\n"), ("current_link_width", "4\n")],
    );
    sys.root_hub("usb40", Some("pci/0000:05:00.0"), "480");
    attrs(
        &sys.0.join("pci/0000:05:00.0"),
        &[("uevent", "PCI_ID=1022:43f9\n"), ("current_link_speed", "16.0 GT/s PCIe\n"), ("current_link_width", "0\n")],
    );

    let tree = sys.run(&[]);
    let line = tree.lines().find(|l| l.starts_with("Controller 0000:02:00.0")).unwrap();
    assert!(line.ends_with("[reported PCIe link: 8 GT/s ×4]"), "{line}");
    assert_eq!(tree.matches("[reported PCIe link").count(), 1, "{tree}");
    let usb2 = node(&tree, "usb2");
    assert!(usb2.contains("[empty ports: 1,3,") && usb2.contains("  [10 root ports on 0000:02:00.0]"), "{usb2}");
    assert!(node(&tree, "usb10").contains("  [12 root ports on 0000:02:00.0]"), "{tree}");
    assert!(node(&tree, "usb3").contains("  [1 root port; controller unknown]"), "{tree}");
    assert!(node(&tree, "usb20").contains("  [1 root port on 0000:03:00.0]"), "{tree}");

    let rows = sys.rows(&["tree", "--format", "jsonl"]);
    let data = |suffix: &str| {
        &rows
            .iter()
            .find(|row| {
                row["type"] == "controller" && row["data"]["id"].as_str().is_some_and(|id| id.ends_with(suffix))
            })
            .unwrap()["data"]
    };
    assert_eq!(data("pci/0000:02:00.0")["pcie_link"], serde_json::json!({"speed_gt_s": 8.0, "width": 4}));
    for suffix in ["pci/0000:03:00.0", "pci/0000:04:00.0", "pci/0000:05:00.0"] {
        let row = data(suffix);
        assert!(row.as_object().unwrap().get("pcie_link").is_none(), "{row}");
    }
    let root = rows
        .iter()
        .find(|row| row["type"] == "root_hub" && row["data"]["path"] == "usb2")
        .unwrap();
    assert_eq!(root["data"]["device"]["max_ports"], 10);
    assert_eq!(root["data"]["controller"], data("pci/0000:02:00.0")["id"]);

    // The root port total is Linux's maxchild, not the visible port count:
    // it stays at 10 while empty labels and filtered-away siblings disappear.
    let attached = sys.run(&["tree", "--hide-empty"]);
    let usb2 = node(&attached, "usb2");
    assert!(usb2.contains("  [10 root ports on 0000:02:00.0]"), "{attached}");
    assert!(!usb2.contains("empty ports"), "{usb2}");
    assert!(node(&attached, "usb10").contains("  [12 root ports on 0000:02:00.0]"), "{attached}");
    assert!(!attached.contains("controller unknown"), "{attached}");
    let iso = sys.run(&["tree", "--only", "iso"]);
    assert!(node_line(&iso, "10-1").is_none(), "{iso}");
    assert!(node(&iso, "usb2").contains("  [10 root ports on 0000:02:00.0]"), "{iso}");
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
    assert_eq!(
        tree,
        sys.rows(&["tree", "--count", "--breakdown", "--iso-threshold", "100", "--int-threshold", "0", "--format", "jsonl"]),
    );
}

#[test]
fn port_pairs_use_reported_peers_even_with_different_numbers_or_no_device() {
    let sys = Sysfs::topology();
    sys.root_hub_status("2");
    sys.root_hub_status("10");
    sys.hub("10-1", "SuperSpeed hub", "5000", "03");
    let index = sys.0.join("devices");
    for (a, b, reciprocal) in [
        ("2-0:1.0/usb2-port2", "10-0:1.0/usb10-port1", true),
        ("2-2:1.0/2-2-port7", "10-1:1.0/10-1-port4", true),
        ("2-0:1.0/usb2-port8", "10-0:1.0/usb10-port8", false),
    ] {
        let (a, b) = (index.join(a), index.join(b));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        symlink(&b, a.join("peer")).unwrap();
        if reciprocal {
            symlink(&a, b.join("peer")).unwrap();
        }
    }
    let tree = sys.run(&["tree"]);
    assert!(tree.contains("Port pairs (kernel): 2-2 ↔ 10-1 · 2-2.7 ↔ 10-1.4\n"), "{tree}");
    let rows = sys.rows(&["tree", "--format", "jsonl"]);
    let pairs = |rows: Vec<Value>| rows.into_iter().find(|r| r["type"] == "controller").unwrap()["data"]["port_pairs"].clone();
    assert_eq!(pairs(rows), serde_json::json!([["2-2", "10-1"], ["2-2.7", "10-1.4"]]));
    for args in [vec!["--hide-empty"], vec!["--only", "iso"]] {
        let mut cmd = vec!["tree", "--format", "jsonl"];
        cmd.extend(args);
        assert_eq!(pairs(sys.rows(&cmd)), serde_json::json!([["2-2", "10-1"]]));
    }
}

#[test]
fn share_compares_vacant_ports_without_conflating_roots_controllers_and_connectors() {
    let sys = Sysfs::new();
    sys.root_hub("usb1", Some("0000:02:00.0"), "480");
    sys.root_hub("usb2", Some("0000:02:00.0"), "10000");
    sys.root_hub("usb3", Some("0000:0b:00.3"), "480");
    sys.hub("1-3", "USB 2 hub", "480", "02");
    sys.hub("1-3.2", "Nested hub", "480", "02");
    sys.audio("1-3.2.1", "0126");
    sys.peripheral("1-3.2.3", "Reader", &[("81", "02", "0040", "00")]);
    sys.root_hub_status("1");
    sys.root_hub_status("2");
    let index = sys.0.join("devices");
    let a = index.join("1-0:1.0/usb1-port3");
    let b = index.join("2-0:1.0/usb2-port1");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    symlink(&b, a.join("peer")).unwrap();
    symlink(&a, b.join("peer")).unwrap();

    let rows = sys.rows(&["share", "1-3.2.1", "1-3.2.2", "1-3.2.3", "1-4", "2-1", "3-1", "--format", "jsonl"]);
    let data: Vec<_> = rows.iter().filter(|r| r["type"] == "port_sharing").map(|r| &r["data"]).collect();
    assert_eq!(data.len(), 5, "{rows:?}");
    assert_eq!(data[0]["candidate"]["occupied"], false);
    assert_eq!(data[0]["candidate"]["observed_ceiling_mbps"], 480.0);
    assert_eq!(data[0]["shared_links"], serde_json::json!([
        {"path": "1-3", "speed_mbps": 480.0}, {"path": "1-3.2", "speed_mbps": 480.0}
    ]));
    assert_eq!(data[1]["candidate"]["product"], "Reader");
    assert_eq!(data[0]["shared_links"], data[1]["shared_links"]);
    assert!(data[2..].iter().all(|d| d["shared_links"].as_array().unwrap().is_empty()));
    assert_eq!(data[2]["same_controller"], true);
    assert_eq!(data[3]["same_controller"], true);
    assert_eq!(data[3]["candidate"]["peer"], "1-3");
    assert_eq!(data[3]["candidate"]["peer_occupied"], true);
    assert_eq!(data[4]["same_controller"], false);
    let human = sys.run(&["share", "1-3.2.1", "1-3.2.2", "1-4"]);
    assert!(human.contains("shared USB links: 1-3 (480 Mb/s), 1-3.2 (480 Mb/s)"), "{human}");
    assert!(human.contains("no shared USB link; same controller"), "{human}");
}

#[test]
fn share_rejects_nonexistent_or_incomplete_routes() {
    let sys = Sysfs::new();
    sys.root_hub("usb1", None, "480");
    sys.audio("1-3.2", "0126"); // Missing parent hub; the root port is not reliably vacant.
    sys.audio("1-4", "0126");
    for (port, reason) in [("1-3", "missing"), ("1-3.2", "missing"), ("1-4.1", "out of range"), ("1-13", "out of range"), ("01-5", "canonical")] {
        let out = sys.command().args(["share", "1-4", port]).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && stderr.contains(reason), "{port}: {stderr}");
    }
    let text = sys.run(&["share", "1-4", "1-5"]);
    assert!(text.contains("no shared USB link; controller relationship unknown"), "{text}");
}

#[test]
fn nested_slow_devices_share_the_boundary_port_but_not_other_multi_tt_ports() {
    let sys = Sysfs::topology();
    let tree = sys.run(&[]);
    let port_line = |path: &str| node(&tree, path);
    let uplink = port_line("2-2");
    let badge = tt_badge(uplink).unwrap();
    assert!(badge.contains("2 used / 12 total") && badge.contains("max 31.91% port 2"), "{badge}");
    assert!(!uplink.contains("uplink:"), "{uplink}");
    assert_eq!(tt_badge(port_line("2-2.2")), Some("port 2"));
    assert_eq!(tt_badge(port_line("2-2.2.1")), Some("port 2"));
    assert_eq!(tt_badge(port_line("2-2.2.2")), Some("port 2"));
    assert_eq!(tt_badge(port_line("2-2.10")), Some("port 10"));
    assert_eq!(tt_badge(port_line("2-3.1")), Some("shared"));
    assert_eq!(tt_badge(port_line("2-3.2")), Some("shared"));
    let shared = tt_badge(port_line("2-3")).unwrap();
    assert!(shared.contains("1 used / 1 total") && shared.contains("max 21.45%"), "{shared}");
    assert_eq!(tt_badge(port_line("2-10")), None);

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

#[test]
fn filtered_multi_tt_badge_includes_hidden_ports_and_their_maximum() {
    let sys = Sysfs::topology();
    sys.peripheral("2-2.11", "Interrupt only", &[("81", "03", "0008", "01")]);

    let full = sys.run(&["tree"]);
    let badge = tt_badge(node(&full, "2-2")).unwrap();
    assert!(badge.contains("3 used / 12 total") && badge.contains("max 31.91% port 2"), "{badge}");

    let selected = sys.run(&["tree", "--only", "int"]);
    assert!(
        node_line(&selected, "2-2.2").is_none() && node_line(&selected, "2-2.10").is_none(),
        "{selected}"
    );
    assert_eq!(tt_badge(node(&selected, "2-2.11")), Some("port 11"));
    let hub = node(&selected, "2-2");
    assert_eq!(tt_badge(hub), Some(badge));
    assert_eq!(demand(hub), "");
    let selected = sys.run(&["tree", "--only", "int", "--int-threshold", "0"]);
    assert_eq!(demand(node(&selected, "2-2")), "INT 0.01% in");
}

fn port<'a>(rows: &'a [Value], path: &str) -> &'a Value {
    &rows.iter().find(|row| row["type"] == "port" && row["data"]["path"] == path).unwrap()["data"]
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
    let mixed = node(&tree, "2-1.1");
    assert_eq!(demand(mixed), "ISO 10.83% in / 5.74% out · INT 3.53% out · BULK 1 in / 1 out");
    assert!(!mixed.contains("[incomplete]"), "{mixed}");
    let unknown = node(&tree, "2-1.2");
    assert_eq!(demand(unknown), "INT ? out");
    assert!(unknown.contains("[incomplete]"), "{unknown}");
    let uplink = node(&tree, "2-1");
    assert_eq!(demand(uplink), "INT (0.05% + ?) out · BULK 1 in / 1 out");
    assert!(tt_badge(uplink).unwrap().contains("max unknown"), "{uplink}");
    assert!(uplink.contains("[incomplete]"), "{uplink}");

    let counted = sys.run(&["tree", "--only", "iso", "--count", "--iso-threshold", "0"]);
    assert_eq!(demand(node(&counted, "2-1")), "ISO 0.53% 2 in / 0.11% 1 out");

    let breakdown = sys.run(&["tree", "--count", "--breakdown", "--iso-threshold", "0.5%"]);
    assert_eq!(
        demand(node(&breakdown, "2-1")),
        "ISO (0.31% modeled + 0.21% payload) 2 in · INT (0.05% payload + ?) 2 out · BULK 1 in / 1 out",
    );

    let breakdown = sys.run(&["tree", "--count", "--breakdown", "--int-threshold", "0"]);
    assert_eq!(
        demand(node(&breakdown, "2-1")),
        "INT 0.01% payload 1 in / (0.05% payload + ?) 2 out · BULK 1 in / 1 out",
    );
    assert_eq!(demand(node(&breakdown, "2-1.2")), "INT ? 1 out");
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
    assert_eq!(demand(node(&tree, "2-1.1.2")), "BULK 2 in / 1 out");
    assert_eq!(demand(node(&tree, "2-1.1.3")), "BULK 1 out");
    assert_eq!(demand(node(&tree, "2-1.1")), "BULK 2 in / 2 out");
    let all_badge = tt_badge(node(&tree, "2-1")).unwrap();

    let bulk_tree = sys.run(&["tree", "--only", "bulk"]);
    assert!(bulk_tree.starts_with("Controller "), "{bulk_tree}");
    let hub = node(&bulk_tree, "2-1");
    assert_eq!(demand(hub), "BULK 2 in / 2 out");
    assert_eq!(tt_badge(hub), Some(all_badge));
    assert!(node_line(&bulk_tree, "2-1.2").is_none(), "{bulk_tree}");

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
    assert_eq!(alias.stdout, bulk_tree.as_bytes());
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
    let mixed = node(&human, "2-2.1.1");
    assert_eq!(demand(mixed), "ISO 23.68% out · INT 1.76% in");
    assert_eq!(demand(node(&human, "2-2.4")), "BULK 1 in");
    let badge = tt_badge(node(&human, "2-2")).unwrap();
    // All downstream periodic traffic shares the same slow-side frame, even
    // though it travels through three physical ports of the high-speed hub.
    assert!(badge.contains("1 used / 1 total") && badge.contains("max 35.33%"), "{badge}");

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
        assert!(node_line(&human, path).is_some(), "{human}");
        assert!(node_line(&human, other_path).is_none() && node_line(&human, "2-2.4").is_none(), "{human}");
        assert_eq!(demand(node(&human, "2-2.1.1")), if kind == "iso" { "ISO 23.68% out" } else { "INT 1.76% in" });
        let hub = node(&human, "2-2");
        assert_eq!(tt_badge(hub), Some(badge));
        assert!(!demand(hub).contains(&other.to_ascii_uppercase()), "{hub}");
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
    let gap = node(&bulk, "9-1.2");
    assert!(gap.contains("[not observed]") && gap.contains("[incomplete]"), "{gap}");
    let hub = node(&bulk, "9-1");
    assert!(hub.contains("[incomplete]"), "{hub}");
    assert_eq!(demand(hub), "");
}

#[test]
fn thresholds_apply_to_unrounded_directional_totals_and_zero_is_always_omitted() {
    let sys = Sysfs::new();
    sys.root_hub("usb2", None, "480");
    sys.audio("2-1", "0000");
    sys.peripheral("2-2", "Tiny commitment", &[("81", "09", "0001", "09")]);
    sys.hub("2-3", "Single-TT hub", "480", "01");
    // 300 B per ms each, or exactly 1% OUT altogether on the fast uplink.
    sys.audio("2-3.1", "012c");
    sys.audio("2-3.2", "012c");
    // 599 B per ms IN rounds up to 1.00%, but is still below the cutoff.
    sys.peripheral("2-3.3", "Capture", &[("81", "09", "0257", "01")]);

    let tree = sys.run(&["tree", "--only", "iso"]);
    let zero = node(&tree, "2-1");
    assert_eq!(demand(zero), "");
    assert!(!zero.contains("[incomplete]"), "{zero}");
    assert_eq!(demand(node(&tree, "2-2")), "");
    assert_eq!(demand(node(&tree, "2-3")), "ISO 1.00% out");

    let tree = sys.run(&["tree", "--only", "iso", "--count", "--breakdown", "--iso-threshold", "0"]);
    assert_eq!(demand(node(&tree, "2-1")), "");
    assert_eq!(demand(node(&tree, "2-2")), "ISO <0.01% modeled 1 in");
    assert_eq!(demand(node(&tree, "2-3")), "ISO 1.00% payload 1 in / 1.00% payload 2 out");
}

#[test]
fn invalid_thresholds_are_rejected() {
    let sys = Sysfs::new();
    for value in ["--iso-threshold=-1", "--iso-threshold=NaN", "--int-threshold=inf", "--int-threshold=abc"] {
        let output = sys.command().args(["tree", value]).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && stderr.contains("expected a finite, non-negative percentage"), "{value}: {stderr}");
    }
}
