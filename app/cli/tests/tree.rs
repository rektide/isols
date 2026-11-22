//! Public CLI topology and transaction translator rendering against synthetic sysfs.
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::symlink,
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

impl Sysfs {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-bus")
            .join(format!("tree-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
        attrs(
            &interface.join("ep_01"),
            &[
                ("bEndpointAddress", "01"),
                ("bmAttributes", "09"),
                ("wMaxPacketSize", packet),
                ("bInterval", "01"),
            ],
        );
    }

    fn run(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_isols"))
            .arg("--sysfs")
            .arg(self.0.join("devices"))
            .args(args)
            .output()
            .unwrap();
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
    let missing = rows
        .iter()
        .find(|row| row["type"] == "port" && row["data"]["path"] == "9-1")
        .unwrap();
    assert_eq!(missing["data"]["parent"], "usb9");
    assert!(missing["data"]["device"].is_null());
    assert!(missing["data"]["link"].is_null());
    let child = rows
        .iter()
        .find(|row| row["type"] == "port" && row["data"]["path"] == "9-1.2")
        .unwrap();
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
    let row = tree
        .iter()
        .find(|row| row["type"] == "port" && row["data"]["path"] == "2-2.2.1")
        .unwrap();
    assert_eq!(row["data"]["parent"], "2-2.2");
    assert_eq!(row["data"]["root_hub"], "usb2");
    assert_eq!(row["data"]["number"], 1);
    let link = links
        .iter()
        .find(|link| link["type"] == "link" && link["data"]["path"] == "2-2.2.1")
        .unwrap();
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
        uplink.contains("shared uplink · 0.86% payload-only lower bound · split timing unknown"),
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
    let link = |path: &str| {
        &rows
            .iter()
            .find(|row| row["type"] == "port" && row["data"]["path"] == path)
            .unwrap()["data"]["link"]
    };
    let translators = link("2-2")["tt"]["translators"].as_array().unwrap();
    assert_eq!(
        translators.iter().map(|tt| tt["port"].as_u64().unwrap()).collect::<Vec<_>>(),
        [2, 10]
    );
    assert!(translators[0]["devices"].as_array().unwrap().contains(&Value::from("2-2.2.1")));
    assert!(translators[0]["devices"].as_array().unwrap().contains(&Value::from("2-2.2.2")));
    let slow = link("2-2.2")["iso_modeled_us"].as_f64().unwrap();
    let fast = link("2-2")["iso_payload_us"].as_f64().unwrap();
    assert!(slow > 300.0 && fast < 10.0, "slow {slow}, fast {fast}");
    let independent = link("2-10")["iso_modeled_us"].as_f64().unwrap();
    assert!((450.0..470.0).contains(&independent));
    assert!(link("2-10")["translator"].is_null());
}
