//! Exercise the public binary against a quiet bus with one selected audio setting.
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU32, Ordering},
};

struct Bus(PathBuf);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Bus {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-bus").join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let bus = Self(root);
        for (path, speed, maxchild, interfaces) in [("usb1", "480", "4", "0"), ("1-1", "480", "4", "1"), ("1-3", "12", "0", "1")] {
            bus.attrs(
                path,
                &[
                    ("speed", speed),
                    ("maxchild", maxchild),
                    ("bConfigurationValue", "1"),
                    ("bNumInterfaces", interfaces),
                ],
            );
        }
        bus.attrs("1-1", &[("bDeviceProtocol", "02")]);
        bus.attrs("1-3", &[("product", "Example DAC")]);
        bus.attrs(
            "1-1:1.0",
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", "1"),
                ("bInterfaceClass", "09"),
                ("bInterfaceProtocol", "02"),
                ("bNumEndpoints", "00"),
            ],
        );
        bus.attrs(
            "1-3:1.0",
            &[
                ("bInterfaceNumber", "00"),
                ("bAlternateSetting", "2"),
                ("bInterfaceClass", "01"),
                ("bNumEndpoints", "01"),
            ],
        );
        bus.attrs(
            "1-3:1.0/ep_01",
            &[
                ("bEndpointAddress", "01"),
                ("bmAttributes", "09"),
                ("wMaxPacketSize", "0246"),
                ("bInterval", "01"),
            ],
        );
        bus
    }
    fn attrs(&self, dir: &str, attrs: &[(&str, &str)]) {
        let dir = self.0.join(dir);
        fs::create_dir_all(&dir).unwrap();
        for (k, v) in attrs {
            fs::write(dir.join(k), v).unwrap();
        }
    }
    fn invoke(&self, args: &[&str]) -> Output {
        self.command().arg("--no-audio").args(args).output().unwrap()
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_isols"));
        cmd.arg("--sysfs").arg(&self.0).arg("--asound").arg(self.0.join("asound"));
        cmd
    }
    fn rows(&self, args: &[&str]) -> Vec<Value> {
        let mut flags = vec!["--format", "jsonl"];
        flags.extend(args);
        let out = self.invoke(&flags);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::str::from_utf8(&out.stdout)
            .unwrap()
            .lines()
            .map(|l| {
                let row: Value = serde_json::from_str(l).unwrap();
                assert_eq!(row["schema"], 1);
                row
            })
            .collect()
    }
}

#[test]
fn endpoint_jsonl_is_active_demand() {
    let rows = Bus::new().rows(&["endpoints"]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let ep = &rows[0]["data"];
    assert_eq!(ep["alternate"], 2);
    assert_eq!(ep["bytes"], 582);
    assert_eq!(ep["interval_us"], 1000);
    assert_eq!(ep["direction"], "OUT");
}

#[test]
fn human_tree_labels_configured_pcm_on_its_usb_port() {
    let bus = Bus::new();
    bus.attrs("1-3", &[("busnum", "1"), ("devnum", "42")]);
    bus.attrs("asound/card7", &[("usbbus", "001/042\n")]);
    for (pcm, format, rate) in [
        ("pcm0p/sub0", "S24_LE", 44_100),
        ("pcm0p/sub1", "S24_3LE", 44_100),
        ("pcm1p/sub0", "S24_3LE", 48_000),
        ("pcm0c/sub0", "FLOAT_LE", 48_000),
        ("pcm2c/sub0", "IEC958_SUBFRAME_LE", 96_000),
    ] {
        let params = format!("format: {format}\nchannels: 2\nrate: {rate} ({rate}/1)\n");
        bus.attrs(&format!("asound/card7/{pcm}"), &[("hw_params", &params)]);
    }
    bus.attrs("asound/card7/pcm1c/sub0", &[("hw_params", "closed\n")]);

    let tree = |args: &[&str]| {
        let out = bus.command().args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let text = tree(&[]);
    let dac = text.lines().find(|l| l.contains("Example DAC")).unwrap();
    assert!(dac.contains("[PCM 48kHz/32f in · 96kHz/?b in · 44.1kHz/24b out · 48kHz/24b out]"), "{dac}");
    assert_eq!(text.matches("[PCM ").count(), 1);
    assert!(!tree(&["tree", "--no-audio"]).contains("[PCM "));
    assert_eq!(tree(&["tree", "--format", "jsonl"]), tree(&["tree", "--format", "jsonl", "--no-audio"]));
}

#[test]
fn move_is_hypothetical_and_requires_a_vacant_port() {
    let bus = Bus::new();
    let before = bus.rows(&["links"]);
    let compare = bus.rows(&["explain", "1-3", "--if-moved-to", "1-1.2"]);
    assert!(
        compare
            .iter()
            .any(|r| r["type"] == "link" && r["scenario"] == "hypothetical" && r["data"]["path"] == "1-1")
    );
    assert_eq!(before, bus.rows(&["links"]));
    let invalid = bus.invoke(&["explain", "1-3", "--if-moved-to", "1-1"]);
    assert!(!invalid.status.success());
}

#[test]
fn bulk_packet_cost_and_periodic_demand_use_different_units() {
    let bus = Bus::new();
    let periodic_before = bus.rows(&["links"]);
    bus.attrs("1-1:1.0", &[("bNumEndpoints", "01")]);
    bus.attrs(
        "1-1:1.0/ep_82",
        &[
            ("bEndpointAddress", "82"),
            ("bmAttributes", "02"),
            ("bInterval", "00"),
            ("wMaxPacketSize", "0200"),
        ],
    );
    let bulk = bus.rows(&["endpoints", "--only", "bulk"]);
    assert_eq!(bulk.len(), 1);
    let ep = &bulk[0]["data"];
    assert_eq!(ep["kind"], "bulk");
    assert_eq!(ep["direction"], "IN");
    assert_eq!(ep["packet_bytes"], 512);
    assert!(ep["interval_us"].is_null());
    let after = bus.rows(&["links"]);
    let link = after.iter().find(|r| r["data"]["path"] == "1-1").unwrap();
    let previous = periodic_before.iter().find(|r| r["data"]["path"] == "1-1").unwrap();
    assert_eq!(link["data"]["estimated_us_per_ms"], previous["data"]["estimated_us_per_ms"]);
    let bound = link["data"]["bulk_endpoints"][0]["payload_us_per_max_packet"].as_f64().unwrap();
    assert!((bound - 512.0 * 8.0 / 480.0).abs() < 1e-9);
}

#[test]
fn unchanged_poll_emits_no_changes() {
    let rows = Bus::new().rows(&["watch", "--count", "2", "--interval-ms", "1"]);
    assert!(rows.iter().any(|r| r["type"] == "device_change" && r["data"]["after"]["path"] == "1-3"));
    assert!(rows.iter().all(|r| r["sample"] == 1));
}

#[test]
fn human_report_escapes_device_supplied_terminal_controls() {
    let bus = Bus::new();
    bus.attrs("1-3", &[("product", "Unexpected\x1b[2J\nlabel")]);
    let report = bus.invoke(&["endpoints"]);
    assert!(report.status.success());
    let text = String::from_utf8(report.stdout).unwrap();
    assert!(!text.contains('\x1b'));
    assert!(!text.contains("\nlabel"));
    assert!(text.contains("Unexpected"));
}

#[cfg(unix)]
#[test]
fn invocation_name_selects_the_same_report_as_an_explicit_subcommand() {
    use std::os::unix::process::CommandExt;
    let bus = Bus::new();
    for (name, view, args) in [
        ("/some/watch-dir/usb-treemap", "tree", &[][..]),
        ("explain-usb", "explain", &["1-3", "--if-moved-to", "1-1.2"][..]),
        ("my-usb-watch", "watch", &["--count", "1"][..]),
        ("/tree/watch/isols", "links", &[][..]),
    ] {
        let alias = Command::new(env!("CARGO_BIN_EXE_isols"))
            .arg0(name)
            .arg("--sysfs")
            .arg(&bus.0)
            .args(["--no-audio", "--format", "jsonl"])
            .args(args)
            .output()
            .unwrap();
        let explicit = bus.invoke(&[&["--format", "jsonl", view][..], args].concat());
        assert!(explicit.status.success());
        assert!(alias.status.success(), "{name}: {}", String::from_utf8_lossy(&alias.stderr));
        assert_eq!(String::from_utf8(alias.stdout).unwrap(), String::from_utf8(explicit.stdout).unwrap(), "{name}");
    }
}
