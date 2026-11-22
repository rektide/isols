//! Sysfs topology path parsing.
//!
//! Device paths look like `usb1` (root hub of bus 1), `1-3` (bus 1, root
//! port 3), and `1-1.2` (bus 1, port 2 of the hub at `1-1`). Interface
//! paths such as `1-1:1.0` are not device paths and never parse here.

/// True for root-hub paths (`usb1`) — the top of a bus.
pub fn is_root_path(path: &str) -> bool {
    match path.strip_prefix("usb") {
        Some(rest) => !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

/// Parse a non-root device path into its bus number and port chain.
///
/// Returns `None` for root-hub paths, interface paths (`1-1:1.0`), and
/// malformed input; port components must be 1..=255 with no leading rules
/// beyond being decimal digits.
pub fn parse_port_path(path: &str) -> Option<(u32, Vec<u8>)> {
    if path.contains(':') || is_root_path(path) {
        return None;
    }
    let (bus, ports) = path.split_once('-')?;
    if bus.is_empty() || !bus.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let bus: u32 = bus.parse().ok()?;
    let mut chain = Vec::new();
    for port in ports.split('.') {
        if port.is_empty() || port == "0" || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u32 = port.parse().ok()?;
        if port > 255 {
            return None;
        }
        chain.push(port as u8);
    }
    if chain.is_empty() {
        return None;
    }
    Some((bus, chain))
}

/// Parent device path: `1-1.2` → `1-1`, `1-3` → `usb1`, `usb1` → `None`.
pub fn parent_path(path: &str) -> Option<String> {
    if is_root_path(path) {
        return None;
    }
    let (bus, chain) = parse_port_path(path)?;
    if chain.len() < 2 {
        return Some(format!("usb{bus}"));
    }
    let kept = chain[..chain.len() - 1].iter().map(|port| port.to_string()).collect::<Vec<_>>().join(".");
    Some(format!("{bus}-{kept}"))
}

/// The port this device occupies on its parent hub.
pub fn last_port(path: &str) -> Option<u8> {
    parse_port_path(path).map(|(_, chain)| *chain.last().expect("chain is nonempty"))
}

/// Hops from the root hub: 0 for root hubs, 1 for their direct children.
pub fn depth(path: &str) -> usize {
    if is_root_path(path) {
        0
    } else {
        parse_port_path(path).map_or(0, |(_, chain)| chain.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_root_paths() {
        for path in ["usb1", "usb12"] {
            assert!(is_root_path(path), "{path}");
        }
        for path in ["1-3", "1-1.2", "usbx", "usb", "usb1x", ""] {
            assert!(!is_root_path(path), "{path}");
        }
    }

    #[test]
    fn parses_port_paths() {
        assert_eq!(parse_port_path("1-3"), Some((1, vec![3])));
        assert_eq!(parse_port_path("1-1.2"), Some((1, vec![1, 2])));
        assert_eq!(parse_port_path("12-2.1.4"), Some((12, vec![2, 1, 4])));
        for bad in ["usb1", "1-1:1.0", "1-", "-3", "1-0", "1-1.", "1..2", "1-1.-2", "x-y", ""] {
            assert_eq!(parse_port_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn walks_parents() {
        assert_eq!(parent_path("usb1"), None);
        assert_eq!(parent_path("1-3"), Some("usb1".into()));
        assert_eq!(parent_path("1-1"), Some("usb1".into()));
        assert_eq!(parent_path("1-1.2"), Some("1-1".into()));
        assert_eq!(parent_path("2-1.1.4"), Some("2-1.1".into()));
    }

    #[test]
    fn reports_last_port_and_depth() {
        assert_eq!(last_port("1-1.2"), Some(2));
        assert_eq!(last_port("1-3"), Some(3));
        assert_eq!(last_port("usb1"), None);
        assert_eq!(depth("usb1"), 0);
        assert_eq!(depth("1-3"), 1);
        assert_eq!(depth("1-1.2"), 2);
        assert_eq!(depth("2-1.1.4"), 3);
    }
}
