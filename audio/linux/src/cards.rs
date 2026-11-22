//! USB sound card discovery in an ALSA procfs tree.
//!
//! USB audio cards register a `usbbus` procfs file holding the USB bus and
//! device numbers that own them, e.g. `001/127`. Cards without the file
//! (PCI, Intel HDA, HDMI, virtual drivers) are not USB devices and are
//! skipped: this library only maps streams that have USB topology.
//!
//! The bus/device pair is the unambiguous identity of the USB device.
//! Textual shortcuts are deliberately avoided: a device on node `1-1.3` can
//! hold `devnum` 2, so matching `usbbus` numbers against sysfs
//! `busnum`/`devnum` values — never against node names — is required.
//! The `usbid` (vendor:product) file is ignored for matching because two
//! identical devices share it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A USB-owned ALSA card and the USB device numbers that own it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbCard {
    /// ALSA card index (the `N` in `cardN`).
    pub index: u32,
    /// USB bus number from `usbbus`.
    pub bus: u32,
    /// USB device address from `usbbus`.
    pub dev: u32,
    /// Card directory, e.g. `/proc/asound/card3`.
    pub path: PathBuf,
}

/// Enumerate USB cards under `proc_asound`, sorted by card index.
///
/// Read errors on the root directory propagate; per-card errors only
/// propagate when they are more than "this card has no `usbbus` file" or
/// "the card vanished mid-scan".
pub fn usb_cards(proc_asound: &Path) -> io::Result<Vec<UsbCard>> {
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(proc_asound)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();

    let mut cards = Vec::new();
    for name in names {
        let Some(index) = card_index(&name) else {
            continue;
        };
        let path = proc_asound.join(&name);
        let busdev = match fs::read_to_string(path.join("usbbus")) {
            Ok(text) => parse_usbbus(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None, // non-USB card
            Err(e) => return Err(e),
        };
        if let Some((bus, dev)) = busdev {
            cards.push(UsbCard {
                index,
                bus,
                dev,
                path,
            });
        }
    }
    cards.sort_by_key(|c| c.index);
    Ok(cards)
}

/// Parse an ALSA card directory name (`card0` … `card255`) to its index.
pub fn card_index(name: &str) -> Option<u32> {
    name.strip_prefix("card")
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|rest| rest.parse().ok())
}

/// Parse `usbbus` contents — `busnum/devnum`, zero-padded by the kernel
/// (e.g. `001/127`); padding and surrounding whitespace are tolerated.
///
/// Returns [`None`] when the text does not carry two numbers.
pub fn parse_usbbus(text: &str) -> Option<(u32, u32)> {
    let (bus, dev) = text.trim().split_once('/')?;
    Some((bus.trim().parse().ok()?, dev.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn card_names_parse_to_indices() {
        assert_eq!(card_index("card0"), Some(0));
        assert_eq!(card_index("card255"), Some(255));
        assert_eq!(card_index("cards"), None);
        assert_eq!(card_index("card"), None);
        assert_eq!(card_index("card01"), Some(1));
        assert_eq!(card_index("pcm0p"), None);
        assert_eq!(card_index("stream0"), None);
    }

    #[test]
    fn usbbus_ignores_zero_padding() {
        assert_eq!(parse_usbbus("001/127\n"), Some((1, 127)));
        assert_eq!(parse_usbbus("3/9\n"), Some((3, 9)));
        assert_eq!(parse_usbbus(" 003 / 009 "), Some((3, 9)));
        assert_eq!(parse_usbbus("only-bus\n"), None);
        assert_eq!(parse_usbbus("001/zz\n"), None);
        assert_eq!(parse_usbbus("\n"), None);
    }

    #[test]
    fn usb_cards_skip_non_usb_and_sort_by_index() {
        let root = crate::tests::temp_root("cards");
        // card1: PCI-style card without usbbus -> skipped.
        fs::create_dir_all(root.join("card1/pcm3p/sub0")).unwrap();
        // card0: USB card.
        fs::create_dir_all(root.join("card0/pcm0p/sub0")).unwrap();
        fs::write(root.join("card0/usbbus"), "001/127\n").unwrap();
        // card10: sorts after card2 numerically, before it textually.
        fs::create_dir_all(root.join("card10")).unwrap();
        fs::write(root.join("card10/usbbus"), "003/009\n").unwrap();
        fs::create_dir_all(root.join("card2")).unwrap();
        fs::write(root.join("card2/usbbus"), "3/10\n").unwrap();
        // Non-card entries are ignored.
        fs::write(root.join("cards"), "  0 [X]: USB-Audio - X\n").unwrap();
        fs::write(root.join("version"), "Advanced Linux Sound Architecture Driver\n").unwrap();

        let cards = usb_cards(&root).unwrap();
        assert_eq!(
            cards.iter().map(|c| (c.index, c.bus, c.dev)).collect::<Vec<_>>(),
            vec![(0, 1, 127), (2, 3, 10), (10, 3, 9)]
        );
        assert_eq!(cards[0].path.file_name().unwrap(), "card0");

        crate::tests::cleanup(root);
    }

    #[test]
    fn missing_root_is_an_error() {
        let missing = crate::tests::temp_root("cards-missing");
        assert!(usb_cards(&missing).is_err());
    }
}
