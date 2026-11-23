//! Optional PCI identity for the physical controllers owning USB root hubs.
use isols_usb::Snapshot;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug)]
pub struct PciController {
    /// Lowercase `vendor:device` as reported by the PCI device's sysfs uevent.
    pub pci_id: String,
    pub vendor: Option<String>,
    pub product: Option<String>,
}

fn read_id(controller: &Path) -> Option<String> {
    let event = fs::read_to_string(controller.join("uevent")).ok()?;
    let id = event.lines().find_map(|line| line.strip_prefix("PCI_ID="))?;
    let (vendor, device) = id.split_once(':')?;
    [vendor, device]
        .iter()
        .all(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| id.to_ascii_lowercase())
}

fn names<'a>(db: &'a str, id: &str) -> (Option<&'a str>, Option<&'a str>) {
    let Some((vendor_id, device_id)) = id.split_once(':') else {
        return (None, None);
    };
    let mut vendor = None;
    for line in db.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(device) = line.strip_prefix('\t') {
            if vendor.is_some()
                && let Some((code, label)) = device.split_once(char::is_whitespace)
                && code.eq_ignore_ascii_case(device_id)
            {
                return (vendor, Some(label.trim()));
            }
        } else if vendor.is_some() {
            break;
        } else if let Some((code, label)) = line.split_once(char::is_whitespace)
            && code.eq_ignore_ascii_case(vendor_id)
        {
            vendor = Some(label.trim());
        }
    }
    (vendor, None)
}

/// Keyed by the same canonical controller directories used in the snapshot.
/// PCI IDs remain available without a local name database. Non-PCI hosts
/// (e.g. platform USB controllers) need not have an entry.
pub fn controllers(usb: &Snapshot, inventory_from: Option<&Path>) -> BTreeMap<String, PciController> {
    let db = std::cell::LazyCell::new(|| {
        ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"]
            .iter()
            .find_map(|p| fs::read_to_string(p).ok())
            .unwrap_or_default()
    });
    let mut paths: std::collections::BTreeSet<_> = usb
        .devices
        .values()
        .filter(|d| d.path.starts_with("usb"))
        .filter_map(|d| d.controller.clone())
        .collect();
    // Read the sibling PCI bus from this sysfs mount only. A flat USB-only
    // fixture must never pick up controllers from the machine running it.
    if let Some(root) = inventory_from.and_then(|p| p.canonicalize().ok())
        && root.ends_with("bus/usb/devices")
        && let Some(bus) = root.ancestors().nth(2)
        && let Ok(entries) = fs::read_dir(bus.join("pci/devices"))
    {
        for entry in entries.flatten() {
            let path = entry.path();
            // UHCI, OHCI, EHCI, xHCI, USB4 and unspecified host. Exclude
            // the USB device-controller class (programming interface fe).
            if let Ok(class) = fs::read_to_string(path.join("class"))
                && matches!(class.trim(), "0x0c0300" | "0x0c0310" | "0x0c0320" | "0x0c0330" | "0x0c0340" | "0x0c0380")
                && let Ok(real) = path.canonicalize()
            {
                paths.insert(real.to_string_lossy().into_owned());
            }
        }
    }
    paths
        .into_iter()
        .filter_map(|path| {
            let pci_id = read_id(Path::new(&path))?;
            let (vendor, product) = names(&db, &pci_id);
            Some((
                path,
                PciController {
                    pci_id,
                    vendor: vendor.map(str::to_owned),
                    product: product.map(str::to_owned),
                },
            ))
        })
        .collect()
}

#[test]
fn names_are_scoped_to_vendor_and_ignore_subsystems() {
    let db = "1111  First\n\t2222  Gadget\n\t\t3333 4444  Board\n3333  Second\n\t2222  Controller\n";
    assert_eq!(names(db, "3333:2222"), (Some("Second"), Some("Controller")));
    assert_eq!(names(db, "1111:3333"), (Some("First"), None));
    assert_eq!(names(db, "aaaa:2222"), (None, None));
}
