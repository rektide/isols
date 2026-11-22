//! ALSA procfs PCM enumeration and `hw_params` parsing.
//!
//! A card exposes its PCM devices as `/proc/asound/cardN/pcmDp` (playback)
//! and `/proc/asound/cardN/pcmDc` (capture) directories; each open substream
//! has a `subK/hw_params` file. A closed substream's file simply reads
//! `closed`, and an opened-but-unconfigured substream lacks the interesting
//! keys, so [`HwParams`] fields are optional and callers decide what counts
//! as a configured stream.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Transfer direction of a PCM device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// `pcmDp` — the application writes samples.
    Playback,
    /// `pcmDc` — the application reads samples.
    Capture,
}

impl Direction {
    /// Lowercase label used in [`crate::Stream::direction`].
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Playback => "playback",
            Direction::Capture => "capture",
        }
    }
}

/// One PCM device directory of a card, e.g. `/proc/asound/card3/pcm0p`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcmDir {
    /// ALSA PCM device number (the `D` in `pcmDp`).
    pub device: u32,
    /// `p` or `c` — the procfs directory suffix.
    pub letter: char,
    /// Direction implied by the suffix.
    pub direction: Direction,
    /// Path of the PCM directory.
    pub path: PathBuf,
}

/// One open-or-closed substream of a PCM device, e.g. `.../pcm0p/sub0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substream {
    /// Substream number (the `K` in `subK`).
    pub number: u32,
    /// Path of the substream directory.
    pub path: PathBuf,
}

/// The subset of `hw_params` this library maps.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HwParams {
    /// ALSA format name, e.g. `S24_LE`.
    pub format: Option<String>,
    /// Sample rate in Hz.
    pub rate_hz: Option<u32>,
    /// Channel count.
    pub channels: Option<u32>,
}

impl HwParams {
    /// A fully configured parameter set, or [`None`] if any field is absent.
    pub fn complete(&self) -> Option<(String, u32, u32)> {
        Some((self.format.clone()?, self.rate_hz?, self.channels?))
    }
}

/// Enumerate a card's PCM device directories, sorted by device number then
/// direction letter. Entries whose names do not match `pcm<p>c` are ignored.
pub fn pcm_dirs(card_dir: &Path) -> io::Result<Vec<PcmDir>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(card_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some((device, letter, direction)) = parse_pcm_name(&name) else {
            continue;
        };
        found.push(PcmDir {
            device,
            letter,
            direction,
            path: entry.path(),
        });
    }
    found.sort_by_key(|a| (a.device, a.letter));
    Ok(found)
}

/// Enumerate a PCM device's substream directories, sorted by number.
pub fn substreams(pcm_dir: &Path) -> io::Result<Vec<Substream>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(pcm_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(number) = name
            .strip_prefix("sub")
            .and_then(|rest| rest.parse::<u32>().ok())
        else {
            continue;
        };
        found.push(Substream {
            number,
            path: entry.path(),
        });
    }
    found.sort_by_key(|s| s.number);
    Ok(found)
}

/// Read and parse a substream's `hw_params` file.
///
/// Returns `Ok(None)` when the file is gone (the substream disappeared
/// mid-scan); other read errors propagate.
pub fn read_hw_params(sub_dir: &Path) -> io::Result<Option<HwParams>> {
    match fs::read_to_string(sub_dir.join("hw_params")) {
        Ok(text) => Ok(Some(parse_hw_params(&text))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Parse `hw_params` file contents.
///
/// Lines look like `format: S24_LE`, `rate: 48000 (48000/1)`,
/// `channels: 2`; a closed substream's file is just `closed`. Unknown keys
/// are ignored and missing keys stay [`None`], so an unconfigured or closed
/// substream parses to an all-[`None`] set ([`HwParams::complete`] then
/// fails).
pub fn parse_hw_params(text: &str) -> HwParams {
    let mut params = HwParams::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "format" => params.format = Some(value.to_string()),
            "rate" => {
                // e.g. "48000 (48000/1)" — the first token is the rate.
                params.rate_hz = value.split_whitespace().next().and_then(|r| r.parse().ok());
            }
            "channels" => params.channels = value.parse().ok(),
            _ => {}
        }
    }
    params
}

/// Parse a PCM directory name like `pcm0p` or `pcm7c`.
pub fn parse_pcm_name(name: &str) -> Option<(u32, char, Direction)> {
    let rest = name.strip_prefix("pcm")?;
    let (device, letter) = rest.split_at_checked(rest.len().checked_sub(1)?)?;
    let direction = match letter {
        "p" => Direction::Playback,
        "c" => Direction::Capture,
        _ => return None,
    };
    Some((device.parse().ok()?, letter.chars().next()?, direction))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: &str = "access: MMAP_INTERLEAVED\n\
                           format: S24_3LE\n\
                           subformat: STD\n\
                           channels: 2\n\
                           rate: 48000 (48000/1)\n\
                           period_size: 128\n\
                           buffer_size: 32768\n";

    #[test]
    fn parses_running_params() {
        let params = parse_hw_params(RUNNING);
        assert_eq!(params.format.as_deref(), Some("S24_3LE"));
        assert_eq!(params.rate_hz, Some(48_000));
        assert_eq!(params.channels, Some(2));
        assert_eq!(
            params.complete(),
            Some(("S24_3LE".to_string(), 48_000, 2))
        );
    }

    #[test]
    fn closed_substream_has_no_params() {
        let params = parse_hw_params("closed\n");
        assert_eq!(params, HwParams::default());
        assert_eq!(params.complete(), None);
    }

    #[test]
    fn missing_fields_stay_none_and_unknown_keys_are_ignored() {
        let params = parse_hw_params("format: S16_LE\noxford: comma\n");
        assert_eq!(params.format.as_deref(), Some("S16_LE"));
        assert_eq!(params.rate_hz, None);
        assert_eq!(params.channels, None);
        assert_eq!(params.complete(), None);
    }

    #[test]
    fn rate_ignores_fraction_suffix_and_tolerates_spacing() {
        let params = parse_hw_params("rate:   96000 (96000/1)  \nchannels:8\nformat:S24_LE");
        assert_eq!(params.rate_hz, Some(96_000));
        assert_eq!(params.channels, Some(8));
        assert_eq!(params.format.as_deref(), Some("S24_LE"));
    }

    #[test]
    fn pcm_names_split_device_direction_letter() {
        assert_eq!(parse_pcm_name("pcm0p"), Some((0, 'p', Direction::Playback)));
        assert_eq!(parse_pcm_name("pcm7c"), Some((7, 'c', Direction::Capture)));
        assert_eq!(parse_pcm_name("pcm12p"), Some((12, 'p', Direction::Playback)));
        assert_eq!(parse_pcm_name("pcm0x"), None);
        assert_eq!(parse_pcm_name("pcm"), None);
        assert_eq!(parse_pcm_name("card0"), None);
    }

    #[test]
    fn direction_labels_are_lowercase() {
        assert_eq!(Direction::Playback.as_str(), "playback");
        assert_eq!(Direction::Capture.as_str(), "capture");
    }

    #[test]
    fn discovers_pcm_dirs_and_substreams_sorted() {
        let root = crate::tests::temp_root("hw-discovery");
        let pcm0p = root.join("card3/pcm0p");
        let pcm0c = root.join("card3/pcm0c");
        fs::create_dir_all(pcm0p.join("sub1")).unwrap();
        fs::create_dir_all(pcm0p.join("sub0")).unwrap();
        fs::create_dir_all(pcm0c.join("sub0")).unwrap();
        fs::create_dir_all(root.join("card3/stream0")).unwrap();
        fs::write(pcm0p.join("sub0/hw_params"), "closed\n").unwrap();
        fs::write(pcm0p.join("sub1/hw_params"), RUNNING).unwrap();

        let pcms = pcm_dirs(&root.join("card3")).unwrap();
        assert_eq!(
            pcms.iter().map(|p| (p.device, p.letter)).collect::<Vec<_>>(),
            vec![(0, 'c'), (0, 'p')]
        );
        assert_eq!(pcms[1].direction, Direction::Playback);

        let subs = substreams(&pcms[1].path).unwrap();
        assert_eq!(subs.iter().map(|s| s.number).collect::<Vec<_>>(), vec![0, 1]);

        // sub0 is closed -> no usable params; sub1 parses.
        assert_eq!(read_hw_params(&subs[0].path).unwrap().unwrap().complete(), None);
        let sub1 = read_hw_params(&subs[1].path).unwrap().unwrap();
        assert_eq!(sub1.format.as_deref(), Some("S24_3LE"));

        crate::tests::cleanup(root);
    }

    #[test]
    fn vanished_hw_params_file_reads_as_none() {
        let root = crate::tests::temp_root("hw-vanished");
        let sub = root.join("pcm0p/sub0");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(read_hw_params(&sub).unwrap(), None);
        crate::tests::cleanup(root);
    }
}
