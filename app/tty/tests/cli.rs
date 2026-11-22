use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn file(&self, name: &str, value: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }

    fn device(&self, name: &str, speed: &str, interfaces: &str) {
        self.file(&format!("{name}/speed"), speed);
        self.file(&format!("{name}/bConfigurationValue"), "1");
        self.file(&format!("{name}/bNumInterfaces"), interfaces);
    }

    fn audio_out(&self, name: &str, packet_hex: &str) {
        self.device(name, "12", "1");
        for (attr, value) in [
            ("bInterfaceNumber", "00"),
            ("bAlternateSetting", "1"),
            ("bNumEndpoints", "01"),
            ("ep_01/bmAttributes", "01"),
            ("ep_01/bEndpointAddress", "01"),
            ("ep_01/wMaxPacketSize", packet_hex),
            ("ep_01/bInterval", "01"),
        ] {
            self.file(&format!("{name}:1.0/{attr}"), value);
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ranks_fixture_links_and_appends_no_duplicate_frames_to_a_pipe() {
    let fixture = Fixture::new("ranked-links");
    fixture.device("usb1", "480", "0");
    fixture.audio_out("1-3", "0246"); // 582 bytes
    fixture.audio_out("1-2", "0126"); // 294 bytes
    fixture.device("1-4", "12", "0"); // a known 0%, not an unknown
    fixture.file("1-1/speed", "12"); // no active configuration/interface count

    let invoke = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_isols-tty"))
            .arg("--sysfs")
            .arg(&fixture.0)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(!output.stdout.contains(&0x1b));
        String::from_utf8(output.stdout).unwrap()
    };
    let once = invoke(&[]);
    let row = |path| {
        once.lines()
            .position(|line| line.split_whitespace().last() == Some(path))
            .unwrap_or_else(|| panic!("missing {path} in {once}"))
    };
    assert!(row("1-3") < row("1-2") && row("1-2") < row("1-4") && row("1-4") < row("1-1"));
    assert!(once.contains("46.1%  1-3"), "{once}");
    assert!(once.contains("0.0%  1-4"), "{once}");
    assert!(once.contains("unknown  1-1"), "{once}");
    assert_eq!(once, invoke(&["--watch", "--interval-ms", "1", "--count", "3"]));

    let bounded = invoke(&["--rows", "1", "--width", "40"]);
    assert!(bounded.lines().all(|line| line.len() <= 40));
    assert!(bounded.contains("46.1%  1-3"));
    assert!(!bounded.contains("1-2"));
    assert!(bounded.contains("1 unknown"));
}

#[test]
fn split_link_shows_its_lower_bound_without_claiming_a_known_reservation() {
    let fixture = Fixture::new("split-link");
    fixture.device("usb1", "480", "0");
    fixture.device("1-2", "480", "0");
    fixture.file("1-2/maxchild", "4");
    fixture.audio_out("1-2.1", "0246");

    let output = Command::new(env!("CARGO_BIN_EXE_isols-tty")).arg("--sysfs").arg(&fixture.0).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let frame = String::from_utf8(output.stdout).unwrap();
    assert!(frame.contains("46.1%  1-2.1"), "{frame}");
    assert!(frame.contains("unknown  1-2  (0.97% accounted)"), "{frame}");
}
