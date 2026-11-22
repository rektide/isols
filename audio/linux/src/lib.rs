//! Reusable ALSA procfs reader mapping active PCM hardware parameters to
//! USB topology.
//!
//! Reads an ALSA procfs tree (`/proc/asound`) to find USB-owned sound
//! cards and their configured PCM substreams, resolves each card's USB
//! device against a sysfs USB devices tree (`/sys/bus/usb/devices`) by its
//! unambiguous bus/device numbers, and reports one [`Stream`] per active
//! substream.
//!
//! # Usage
//!
//! ```no_run
//! use std::path::Path;
//!
//! let streams = isols_alsa::streams(
//!     Path::new("/proc/asound"),
//!     Path::new("/sys/bus/usb/devices"),
//! )?;
//! for s in streams {
//!     println!("{s:?}");
//! }
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # What counts as active
//!
//! A substream produces a [`Stream`] only when it is open **and** its
//! `hw_params` file carries a format, rate, and channel count. Closed
//! substreams (`closed` in the file) and opened-but-unconfigured ones are
//! skipped. Caveat: sound servers such as PipeWire and PulseAudio keep
//! devices open with parameters configured even when idle, so an
//! idle-held playback stream is reported exactly like a playing one.
//! Distinguish them with the substream's `status` procfs file
//! (`state: RUNNING`) if needed — this library does not read it.
//!
//! # USB mapping
//!
//! Cards expose their USB identity in the `usbbus` procfs file as
//! zero-padded `busnum/devnum` (e.g. `001/127`). Matching is numeric,
//! against sysfs `busnum`/`devnum` attributes — never textual against node
//! names, because a device address and its port path are unrelated numbers
//! (the device on node `1-1.3` can hold `devnum` 2). Cards without a
//! `usbbus` file (PCI, Intel HDA, HDMI, virtual drivers) and cards whose
//! USB device has no entry under `sys_usb_devices` produce no streams.
//! The vendor:product `usbid` file is deliberately ignored for matching:
//! two identical devices share it.
//!
//! # Error policy
//!
//! Missing or unreadable roots return [`io::Error`] (the caller named a
//! wrong path). Per-entry failures below the roots are best-effort:
//! entries that vanish mid-scan (or lack the expected attributes, like
//! USB interface directories) are skipped, and other unexpected read
//! errors propagate. A scan that overlaps device hotplug therefore yields
//! a consistent-but-possibly-shorter snapshot, never a fabricated entry.
//!
//! # Determinism
//!
//! Output is sorted by card index, then PCM device number and direction,
//! then substream number, so equal inputs give equal output
//! ([`Stream`] is [`PartialEq`]).

mod cards;
mod hw_params;
mod usb;
mod width;

pub use cards::{card_index, parse_usbbus, usb_cards, UsbCard};
pub use hw_params::{
    parse_hw_params, parse_pcm_name, pcm_dirs, read_hw_params, substreams, Direction, HwParams,
    PcmDir, Substream,
};
pub use usb::{node_index, NodeIndex};
pub use width::{nominal_bytes_per_ms, physical_width_bytes};

use std::io;
use std::path::Path;

/// One active ALSA PCM substream on a USB audio device, joined with its
/// USB topology node.
///
/// Field order and names are the serde serialization contract (derive with
/// default settings).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Stream {
    /// USB node path under the sysfs devices tree, e.g. `"1-3"` or
    /// `"1-1.4"` — the port-path label isols uses for links and movers.
    /// Root hubs appear as `"usbN"`; a sound card never owns one.
    pub path: String,
    /// `"playback"` or `"capture"`.
    pub direction: String,
    /// Configured sample rate in Hz.
    pub rate_hz: u32,
    /// Configured channel count.
    pub channels: u32,
    /// ALSA `hw_params` format name, e.g. `"S24_3LE"`.
    pub format: String,
    /// Nominal PCM bytes per millisecond:
    /// `rate_hz × channels × physical transport width ÷ 1000`.
    ///
    /// This is a demand figure calculated from the active hardware
    /// parameters — the README's "nominal PCM" — not a measurement of bus
    /// traffic and not the endpoint's `wMaxPacketSize` ceiling (a 582 B/ms
    /// OUT ceiling is the USB mode's maximum payload, a different number
    /// owned by descriptor analysis).
    ///
    /// The transport width is the byte size of one audio sample on the
    /// wire — the transport subslot size of the selected USB mode. For
    /// snd-usb-audio the ALSA format pins it: a 3-byte-subslot 24-bit mode
    /// is exposed as `S24_3LE` (counting 3), a 4-byte-subslot mode as
    /// `S24_LE` (counting 4, matching its 4-byte ALSA hardware buffer).
    /// A non-standard driver mapping of `S24_LE` onto a 3-byte-subslot
    /// mode would overstate this figure by a third; verify against the
    /// USB descriptors when wire-exact numbers matter.
    ///
    /// [`None`] when the format's physical width is unknown (`DSD_*`,
    /// `IEC958_SUBFRAME_*`, companded formats, anything unrecognized):
    /// unknown is reported as [`None`], never as zero.
    pub bytes_per_ms: Option<f64>,
    /// Unique substream identity in procfs terms:
    /// `"card{N}/pcm{D}{p|c}/sub{K}"`, e.g. `"card3/pcm0p/sub0"`. The
    /// `p`/`c` letter matches [`Self::direction`].
    pub pcm: String,
}

/// Enumerate active ALSA PCM substreams on USB audio devices.
///
/// * `proc_asound` — an ALSA procfs tree, typically `/proc/asound`.
/// * `sys_usb_devices` — a sysfs USB devices tree, typically
///   `/sys/bus/usb/devices`.
///
/// See the crate documentation for activity, mapping, error, and ordering
/// semantics.
pub fn streams(proc_asound: &Path, sys_usb_devices: &Path) -> io::Result<Vec<Stream>> {
    let nodes = usb::node_index(sys_usb_devices)?;
    let mut streams = Vec::new();
    for card in cards::usb_cards(proc_asound)? {
        let Some(node) = nodes.node(card.bus, card.dev) else {
            // USB device absent from the topology tree (hotplug race, or a
            // procfs/sysfs pair from different moments): skip the card.
            continue;
        };
        let node = node.to_string();
        for pcm in hw_params::pcm_dirs(&card.path)? {
            for sub in hw_params::substreams(&pcm.path)? {
                let Some(params) = hw_params::read_hw_params(&sub.path)? else {
                    continue;
                };
                let Some((format, rate_hz, channels)) = params.complete() else {
                    continue;
                };
                let bytes_per_ms = width::nominal_bytes_per_ms(rate_hz, channels, &format);
                streams.push(Stream {
                    path: node.clone(),
                    direction: pcm.direction.as_str().to_string(),
                    rate_hz,
                    channels,
                    format,
                    bytes_per_ms,
                    pcm: format!(
                        "card{}/pcm{}{}/sub{}",
                        card.index, pcm.device, pcm.letter, sub.number
                    ),
                });
            }
        }
    }
    Ok(streams)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// A unique scratch directory for one test's fixture tree.
    pub(crate) fn temp_root(label: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("isols-alsa-{}-{n}-{label}", std::process::id()))
    }

    /// Best-effort removal of a finished fixture tree.
    pub(crate) fn cleanup(root: PathBuf) {
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod lib_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// Build a synthetic host mirroring the reference machine: four USB
    /// cards (one idle-held by a sound server, two configured, one whose
    /// USB device is missing from sysfs) plus a PCI card that must be
    /// skipped.
    fn fixture() -> (PathBuf, PathBuf) {
        let proc_asound = tests::temp_root("streams-proc");
        let sys_usb = tests::temp_root("streams-usb");

        let write = |path: &Path, text: &str| fs::write(path, text).unwrap();

        // Non-USB card: no usbbus file -> skipped entirely.
        fs::create_dir_all(proc_asound.join("card1/pcm3p/sub0")).unwrap();
        write(&proc_asound.join("card1/pcm3p/sub0/hw_params"), "closed\n");

        // card0: BS5P-ARC on bus 1 dev 127, S16_LE playback.
        fs::create_dir_all(proc_asound.join("card0/pcm0p/sub0")).unwrap();
        write(&proc_asound.join("card0/usbbus"), "001/127\n");
        write(
            &proc_asound.join("card0/pcm0p/sub0/hw_params"),
            "access: MMAP_INTERLEAVED\nformat: S16_LE\nsubformat: STD\nchannels: 2\nrate: 48000 (48000/1)\nperiod_size: 128\nbuffer_size: 32768\n",
        );

        // card3: X-Fi on bus 3 dev 9; only closed capture and secondary
        // playback devices, so it contributes no streams despite being USB.
        fs::create_dir_all(proc_asound.join("card3/pcm0c/sub0")).unwrap();
        fs::create_dir_all(proc_asound.join("card3/pcm1p/sub0")).unwrap();
        write(&proc_asound.join("card3/usbbus"), "003/009\n");
        write(&proc_asound.join("card3/pcm0c/sub0/hw_params"), "closed\n");
        write(&proc_asound.join("card3/pcm1p/sub0/hw_params"), "closed\n");
        write(&proc_asound.join("card3/stream0"), "not a pcm dir\n");

        // card4: WEILIANG on bus 1 dev 2 (node 1-1.3, not "1-2").
        fs::create_dir_all(proc_asound.join("card4/pcm0p/sub0")).unwrap();
        write(&proc_asound.join("card4/usbbus"), "001/002\n");
        write(
            &proc_asound.join("card4/pcm0p/sub0/hw_params"),
            "access: RW_INTERLEAVED\nformat: S24_3LE\nsubformat: STD\nchannels: 2\nrate: 96000 (96000/1)\nperiod_size: 128\nbuffer_size: 4096\n",
        );

        // card5: USB card whose device has no sysfs entry -> no streams.
        fs::create_dir_all(proc_asound.join("card5/pcm0p/sub0")).unwrap();
        write(&proc_asound.join("card5/usbbus"), "002/007\n");
        write(
            &proc_asound.join("card5/pcm0p/sub0/hw_params"),
            "format: S16_LE\nchannels: 2\nrate: 48000 (48000/1)\n",
        );

        // USB topology: devices, a root hub, and an interface entry with
        // no busnum/devnum.
        let device = |name: &str, bus: u32, dev: u32| {
            let dir = sys_usb.join(name);
            fs::create_dir_all(&dir).unwrap();
            write(&dir.join("busnum"), &format!("{bus}\n"));
            write(&dir.join("devnum"), &format!("{dev}\n"));
        };
        device("usb1", 1, 1);
        device("1-1", 1, 123);
        device("1-1.3", 1, 2);
        device("1-1.4", 1, 127);
        device("3-3.4.1", 3, 9);
        fs::create_dir_all(sys_usb.join("3-3.4.1:1.0")).unwrap();

        (proc_asound, sys_usb)
    }

    #[test]
    fn maps_configured_streams_to_usb_nodes() {
        let (proc_asound, sys_usb) = fixture();
        let streams = streams(&proc_asound, &sys_usb).unwrap();

        assert_eq!(
            streams,
            vec![
                Stream {
                    path: "1-1.4".to_string(),
                    direction: "playback".to_string(),
                    rate_hz: 48_000,
                    channels: 2,
                    format: "S16_LE".to_string(),
                    bytes_per_ms: Some(192.0),
                    pcm: "card0/pcm0p/sub0".to_string(),
                },
                Stream {
                    path: "1-1.3".to_string(),
                    direction: "playback".to_string(),
                    rate_hz: 96_000,
                    channels: 2,
                    format: "S24_3LE".to_string(),
                    bytes_per_ms: Some(576.0),
                    pcm: "card4/pcm0p/sub0".to_string(),
                },
            ]
        );
        tests::cleanup(proc_asound);
        tests::cleanup(sys_usb);
    }

    #[test]
    fn closed_and_unmatched_entries_yield_nothing_and_order_is_stable() {
        let (proc_asound, sys_usb) = fixture();
        let first = streams(&proc_asound, &sys_usb).unwrap();
        let second = streams(&proc_asound, &sys_usb).unwrap();
        assert_eq!(first, second);
        for s in &first {
            assert!(s.direction == "playback" || s.direction == "capture");
            assert!(s.pcm.starts_with("card"));
        }
        tests::cleanup(proc_asound);
        tests::cleanup(sys_usb);
    }

    #[test]
    fn missing_roots_are_errors() {
        let missing = tests::temp_root("streams-missing");
        let (proc_asound, sys_usb) = fixture();
        assert!(streams(&missing, &sys_usb).is_err());
        assert!(streams(&proc_asound, &missing).is_err());
        tests::cleanup(proc_asound);
        tests::cleanup(sys_usb);
        tests::cleanup(missing);
    }

    #[test]
    #[ignore = "requires a live ALSA/USB host; run with --ignored"]
    fn maps_live_host_topology() {
        let streams =
            streams(Path::new("/proc/asound"), Path::new("/sys/bus/usb/devices")).unwrap();
        let mut identities: Vec<&str> = Vec::new();
        for s in &streams {
            assert!(!s.path.is_empty(), "every stream needs a USB node");
            assert!(s.direction == "playback" || s.direction == "capture");
            assert!(s.rate_hz > 0 && s.channels > 0);
            assert!(!s.format.is_empty());
            assert!(s.bytes_per_ms.is_none_or(|b| b > 0.0));
            identities.push(&s.pcm);
        }
        identities.sort_unstable();
        let count = identities.len();
        identities.dedup();
        assert_eq!(identities.len(), count, "pcm identities must be unique");
    }
}

#[cfg(test)]
mod serialize_tests {
    use super::Stream;
    use serde::Serialize;
    use serde::ser;

    /// Minimal string-token serializer proving the derive's field names,
    /// order, and value encodings without a JSON dependency. Only the
    /// types `Stream` actually uses are recorded; everything else errors.
    #[derive(Default)]
    struct Tokens(Vec<String>);

    /// Error type for the token serializer: implements
    /// `serde::ser::Error` as serde requires.
    #[derive(Debug)]
    struct TokenError(String);

    impl std::fmt::Display for TokenError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "token serializer: {}", self.0)
        }
    }

    impl std::error::Error for TokenError {}

    impl ser::Error for TokenError {
        fn custom<T: std::fmt::Display>(msg: T) -> Self {
            TokenError(msg.to_string())
        }
    }

    impl Tokens {
        fn push(&mut self, token: String) -> Result<(), TokenError> {
            self.0.push(token);
            Ok(())
        }

        fn unsupported() -> TokenError {
            TokenError("Stream contains only strings, u32, f64, and Option<f64>".to_string())
        }
    }

    impl ser::Serializer for &mut Tokens {
        type Ok = ();
        type Error = TokenError;
        type SerializeSeq = ser::Impossible<(), TokenError>;
        type SerializeTuple = ser::Impossible<(), TokenError>;
        type SerializeTupleStruct = ser::Impossible<(), TokenError>;
        type SerializeTupleVariant = ser::Impossible<(), TokenError>;
        type SerializeMap = ser::Impossible<(), TokenError>;
        type SerializeStruct = Self;
        type SerializeStructVariant = ser::Impossible<(), TokenError>;

        fn serialize_bool(self, _v: bool) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_i8(self, _v: i8) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_i16(self, _v: i16) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_i32(self, _v: i32) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_i64(self, _v: i64) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_u8(self, _v: u8) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_u16(self, _v: u16) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_u32(self, v: u32) -> Result<(), TokenError> {
            self.push(format!("u:{v}"))
        }

        fn serialize_u64(self, _v: u64) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_f32(self, _v: f32) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_f64(self, v: f64) -> Result<(), TokenError> {
            self.push(format!("f:{v}"))
        }

        fn serialize_char(self, _v: char) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_str(self, v: &str) -> Result<(), TokenError> {
            self.push(format!("str:{v}"))
        }

        fn serialize_bytes(self, _v: &[u8]) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_none(self) -> Result<(), TokenError> {
            self.push("null".to_string())
        }

        fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), TokenError> {
            value.serialize(self)
        }

        fn serialize_unit(self) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_unit_struct(self, _name: &'static str) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_unit_variant(
            self,
            _name: &'static str,
            _index: u32,
            _variant: &'static str,
        ) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            value: &T,
        ) -> Result<(), TokenError> {
            value.serialize(self)
        }

        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            _index: u32,
            _variant: &'static str,
            _value: &T,
        ) -> Result<(), TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_tuple_struct(
            self,
            _name: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleStruct, TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_tuple_variant(
            self,
            _name: &'static str,
            _index: u32,
            _variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleVariant, TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, TokenError> {
            Err(Tokens::unsupported())
        }

        fn serialize_struct(
            self,
            name: &'static str,
            len: usize,
        ) -> Result<Self::SerializeStruct, TokenError> {
            self.push(format!("struct:{name}:{len}"))?;
            Ok(self)
        }

        fn serialize_struct_variant(
            self,
            _name: &'static str,
            _index: u32,
            _variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeStructVariant, TokenError> {
            Err(Tokens::unsupported())
        }
    }

    impl ser::SerializeStruct for &mut Tokens {
        type Ok = ();
        type Error = TokenError;

        fn serialize_field<T: ?Sized + Serialize>(
            &mut self,
            key: &'static str,
            value: &T,
        ) -> Result<(), TokenError> {
            self.0.push(format!("key:{key}"));
            value.serialize(&mut **self)
        }

        fn end(self) -> Result<(), TokenError> {
            Ok(())
        }
    }

    #[test]
    fn serializes_with_contract_names_and_order() {
        let stream = Stream {
            path: "1-3".to_string(),
            direction: "playback".to_string(),
            rate_hz: 48_000,
            channels: 2,
            format: "S24_3LE".to_string(),
            bytes_per_ms: Some(288.0),
            pcm: "card4/pcm0p/sub0".to_string(),
        };
        let mut tokens = Tokens::default();
        stream.serialize(&mut tokens).unwrap();

        assert_eq!(
            tokens.0,
            vec![
                "struct:Stream:7",
                "key:path",
                "str:1-3",
                "key:direction",
                "str:playback",
                "key:rate_hz",
                "u:48000",
                "key:channels",
                "u:2",
                "key:format",
                "str:S24_3LE",
                "key:bytes_per_ms",
                "f:288",
                "key:pcm",
                "str:card4/pcm0p/sub0",
            ]
        );
    }

    #[test]
    fn unknown_bytes_per_ms_serializes_as_null() {
        let stream = Stream {
            path: "1-1.4".to_string(),
            direction: "capture".to_string(),
            rate_hz: 48_000,
            channels: 2,
            format: "DSD_U16_LE".to_string(),
            bytes_per_ms: None,
            pcm: "card0/pcm0c/sub0".to_string(),
        };
        let mut tokens = Tokens::default();
        stream.serialize(&mut tokens).unwrap();
        assert_eq!(tokens.0[12], "null");
    }
}
