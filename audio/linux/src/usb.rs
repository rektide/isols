//! USB sysfs topology lookup: `(busnum, devnum)` → device node name.
//!
//! `/sys/bus/usb/devices` mixes physical devices (`usb1`, `1-3`,
//! `1-1.4`) with configuration-interface entries (`1-3:1.0`). Only device
//! entries carry `busnum`/`devnum` attributes, so interface entries are
//! skipped naturally. Node names are the port-path labels used throughout
//! isols (`1-3` in the README example); they are *not* device addresses —
//! `devnum` and port path are unrelated numbers — which is exactly why the
//! lookup keys on the numeric identity instead of guessing from names.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

/// Index of USB devices by their unambiguous `(busnum, devnum)` identity.
#[derive(Debug, Clone, Default)]
pub struct NodeIndex {
    nodes: HashMap<(u32, u32), String>,
}

impl NodeIndex {
    /// The USB node path owning `(bus, dev)`, e.g. `1-3` or `1-1.4`.
    pub fn node(&self, bus: u32, dev: u32) -> Option<&str> {
        self.nodes.get(&(bus, dev)).map(String::as_str)
    }

    /// Number of device nodes indexed.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether no device was indexed.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// Build the index from a devices directory (typically
/// `/sys/bus/usb/devices`), sorted by entry name for determinism.
///
/// Entries without readable `busnum`/`devnum` (interface symlinks, vanished
/// devices) are skipped; other read errors propagate.
pub fn node_index(devices_dir: &Path) -> io::Result<NodeIndex> {
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(devices_dir)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();

    let mut nodes = HashMap::new();
    for name in names {
        let dir = devices_dir.join(&name);
        let bus = read_u32_attr(&dir.join("busnum"))?;
        let dev = read_u32_attr(&dir.join("devnum"))?;
        if let (Some(bus), Some(dev)) = (bus, dev) {
            nodes.insert((bus, dev), name);
        }
    }
    Ok(NodeIndex { nodes })
}

/// Read a sysfs integer attribute. Missing files are [`None`]; unparsable
/// contents are [`None`] too; other read errors propagate.
fn read_u32_attr(path: &Path) -> io::Result<Option<u32>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.trim().parse().ok()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn indexes_devices_and_skips_interfaces() {
        let root = crate::tests::temp_root("usb");
        let device = |name: &str, bus: u32, dev: u32| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("busnum"), format!("{bus}\n")).unwrap();
            fs::write(dir.join("devnum"), format!("{dev}\n")).unwrap();
        };
        device("usb1", 1, 1);
        device("1-1", 1, 123);
        device("1-1.3", 1, 2); // devnum 2 on node 1-1.3: the trap textual matching falls into.
        device("1-1.4", 1, 127);
        device("3-3.4.1", 3, 9);
        // Interface entry: has neither attribute, must be skipped.
        fs::create_dir_all(root.join("3-3.4.1:1.0")).unwrap();

        let index = node_index(&root).unwrap();
        assert_eq!(index.len(), 5);
        assert_eq!(index.node(1, 127), Some("1-1.4"));
        assert_eq!(index.node(3, 9), Some("3-3.4.1"));
        assert_eq!(index.node(1, 2), Some("1-1.3"));
        assert_eq!(index.node(1, 123), Some("1-1"));
        assert_eq!(index.node(1, 1), Some("usb1"));
        assert_eq!(index.node(3, 10), None);

        crate::tests::cleanup(root);
    }

    #[test]
    fn unparsable_attributes_are_skipped() {
        let root = crate::tests::temp_root("usb-unparsable");
        fs::create_dir_all(root.join("1-3")).unwrap();
        fs::write(root.join("1-3/busnum"), "1\n").unwrap();
        fs::write(root.join("1-3/devnum"), "not-a-number\n").unwrap();
        let index = node_index(&root).unwrap();
        assert!(index.is_empty());
        assert_eq!(index.node(1, 3), None);

        crate::tests::cleanup(root);
    }

    #[test]
    fn missing_root_is_an_error() {
        let missing = crate::tests::temp_root("usb-missing");
        assert!(node_index(&missing).is_err());
    }
}
