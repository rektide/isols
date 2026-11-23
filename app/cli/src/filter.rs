use isols_budget::topology::{is_root_path, parent_path};
use isols_usb::{Kind, Snapshot};
use std::collections::BTreeSet;

/// Keep the selected endpoints and the paths they travel, then let the budget
/// model recalculate both link and translator demand from that projection.
pub fn by_kind(usb: &mut Snapshot, kind: Kind) {
    let mut routes = BTreeSet::new();
    for (path, device) in &usb.devices {
        // Root hubs have no physical uplink. An incomplete device, on the
        // other hand, might carry this kind even if no endpoint was readable.
        if is_root_path(path) || (device.complete && !device.endpoints.iter().any(|ep| ep.kind == kind)) {
            continue;
        }
        let mut next = Some(path.clone());
        while let Some(path) = next {
            // Keep walking through unobserved hubs so any known ancestors on
            // the route are retained. The tree renders the missing nodes.
            next = parent_path(&path);
            if !routes.insert(path) {
                break;
            }
        }
    }
    usb.devices.retain(|path, device| {
        if !routes.contains(path) {
            return false;
        }
        let root = is_root_path(path);
        device.endpoints.retain(|ep| !root && ep.kind == kind);
        true
    });
}
