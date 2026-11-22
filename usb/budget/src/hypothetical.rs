//! Pure, validated hypothetical leaf moves.
//!
//! [`move_leaf`] answers "what if this device were plugged into that vacant
//! port?" without touching the system: it re-keys the device in a cloned
//! snapshot with the *same selected settings* — endpoints, speed, and
//! descriptors unchanged — so [`crate::links`] can rank the resulting
//! commitments and callers can diff before and after. The returned snapshot
//! carries a warning naming the hypothesis so predicted numbers never
//! masquerade as observed ones.

use isols_usb::Snapshot;

use crate::model::{SPEED_EPS, SUPER_SPEED_MBPS};
use crate::topology;

/// Re-key the leaf device at `from` to the vacant port path `to`, keeping
/// its device settings unchanged.
///
/// `to` uses the sysfs path the device would occupy: `1-1.2` for port 2 of
/// the hub at `1-1`, or `1-4` for a direct root port. The move is validated
/// against the snapshot's topology and rejected with a human-readable
/// reason when it could not happen as asked:
///
/// * `from` must name a present, non-root device with nothing beneath it;
/// * `to` must be a well-formed, vacant port path whose parent hub exists,
///   has a known port count, and has a port in range — the parent may be a
///   root hub, so moves to vacant direct root ports work;
/// * the path to `to` must be present down to (and including) its root hub;
/// * every segment on the new path must sustain the device's negotiated
///   speed — a 480 Mb/s device cannot keep its settings behind a full-speed
///   hub — and a legacy (USB 2) device cannot join a SuperSpeed logical
///   bus at all: it would enumerate on that bus's USB 2 companion instead;
/// * unknown ancestor speeds cannot be checked and are allowed.
///
/// The device's controller field follows the new bus.
pub fn move_leaf(s: &Snapshot, from: &str, to: &str) -> Result<Snapshot, String> {
    let dev = s.devices.get(from).ok_or_else(|| format!("no device at '{from}' in this snapshot"))?;
    if topology::is_root_path(from) {
        return Err(format!("'{from}' is a root hub, not a movable device"));
    }
    let child_prefix = format!("{from}.");
    if s.devices.keys().any(|k| k.starts_with(&child_prefix)) {
        return Err(format!("devices sit beneath '{from}'; only leaf devices can be moved hypothetically"));
    }
    if to == from {
        return Err(format!("'{from}' is already at that port"));
    }
    if topology::is_root_path(to) {
        return Err(format!("'{to}' names a root hub; move to a port path such as '1-1.2' or '1-4'"));
    }
    let (_, chain) = topology::parse_port_path(to).ok_or_else(|| format!("'{to}' is not a valid port path (expected forms like '1-1.2')"))?;

    let parent = topology::parent_path(to).expect("port paths have parents");
    let parent_dev = s
        .devices
        .get(&parent)
        .ok_or_else(|| format!("target parent '{parent}' is not present in this snapshot"))?;
    let max_ports = parent_dev.max_ports.ok_or_else(|| format!("target hub '{parent}' reports no port count"))?;
    let port = u32::from(*chain.last().expect("chain is nonempty"));
    if !(1..=u32::from(max_ports)).contains(&port) {
        return Err(format!("port {port} is outside hub '{parent}' (ports 1..={max_ports})"));
    }
    if s.devices.contains_key(to) {
        return Err(format!("port '{to}' is already occupied"));
    }

    // The whole ancestor chain must exist up to its root hub and must not
    // pass through the moving device.
    let root = ancestors_to_root(&parent).ok_or_else(|| format!("'{parent}' does not reach a root-hub path"))?;
    let mut ancestor = parent.clone();
    loop {
        if ancestor == from {
            return Err(format!("target '{to}' lies beneath '{from}'"));
        }
        if !topology::is_root_path(&ancestor) && !s.devices.contains_key(&ancestor) {
            return Err(format!("'{ancestor}' on the target path is not present in this snapshot"));
        }
        if ancestor == root {
            break;
        }
        ancestor = topology::parent_path(&ancestor).expect("inner loop stops at root");
    }
    if !s.devices.contains_key(&root) {
        return Err(format!("root hub '{root}' is not present in this snapshot"));
    }

    // Same-settings feasibility: every segment on the new path, including
    // the target port's hub, must sustain the device's negotiated speed,
    // and legacy devices cannot join a SuperSpeed logical bus at all.
    if let Some(dev_speed) = dev.speed_mbps {
        let mut segment = parent.clone();
        loop {
            if let Some(seg_speed) = s.devices.get(&segment).and_then(|d| d.speed_mbps) {
                if seg_speed >= SUPER_SPEED_MBPS && dev_speed < SUPER_SPEED_MBPS {
                    return Err(format!(
                        "target '{to}' sits on the SuperSpeed bus at '{segment}'; \
                         a USB 2 device at {dev_speed} Mb/s would enumerate on that \
                         bus's USB 2 side instead, changing its path"
                    ));
                }
                if seg_speed + SPEED_EPS < dev_speed {
                    return Err(format!(
                        "the link to '{segment}' runs at {seg_speed} Mb/s and cannot sustain \
                         the device's {dev_speed} Mb/s without renegotiating its settings"
                    ));
                }
            }
            if segment == root {
                break;
            }
            segment = topology::parent_path(&segment).expect("inner loop stops at root");
        }
    }

    // Pure rebuild: clone, re-key, refresh the controller, record the
    // hypothesis. Endpoint settings, speed, and completeness are untouched.
    let mut out = s.clone();
    let mut moved_dev = out.devices.remove(from).expect("checked above");
    let label = moved_dev.product.clone().unwrap_or_else(|| from.to_string());
    moved_dev.path = to.to_string();
    moved_dev.controller = s.devices.get(&root).and_then(|root_dev| root_dev.controller.clone());
    out.devices.insert(to.to_string(), moved_dev);
    out.warnings
        .push(format!("hypothetical: '{label}' moved from '{from}' to '{to}' with unchanged device settings"));
    Ok(out)
}

/// Walk parent paths to the root-hub form, accepting a root path itself.
fn ancestors_to_root(path: &str) -> Option<String> {
    let mut cur = path.to_string();
    loop {
        if topology::is_root_path(&cur) {
            return Some(cur);
        }
        cur = topology::parent_path(&cur)?;
    }
}
