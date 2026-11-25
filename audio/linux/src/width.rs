//! Physical transport width of ALSA sample formats and nominal PCM calculation.
//!
//! ALSA format names describe how samples sit in memory. For USB audio the
//! bytes that matter to the link budget are the bytes on the wire: the
//! transport subslot size of the selected mode. For the snd-usb-audio driver
//! the two coincide — a 3-byte-subslot 24-bit mode is exposed as `S24_3LE`
//! and a 4-byte-subslot mode as `S24_LE` — so the format string itself pins
//! the physical width. Formats whose physical width cannot be established
//! from the ALSA name (DSD bitstreams, IEC958 frames, companded formats)
//! map to [`None`].

/// Byte size of one audio sample on the transport for `format`, when known.
///
/// This is the sample-carrying width — the USB transport subslot size of the
/// selected mode for USB Audio Class streams — not the ALSA ring-buffer
/// container width where the two could differ. `S24_LE` maps to 4: the ALSA
/// hardware buffer holds 4-byte containers, and snd-usb-audio only exposes a
/// 24-bit mode as `S24_LE` when the descriptor's `bSubslotSize` is 4. The
/// 3-byte-subslot 24-bit wire format is exposed as `S24_3LE` and maps to 3.
/// A non-standard driver mapping of `S24_LE` onto a 3-byte-subslot mode
/// would make this width overstate the wire bytes by a third; verify against
/// the USB descriptors when wire-exact figures matter.
///
/// Returns [`None`] for formats with no established physical width
/// (`IEC958_SUBFRAME_*`, `DSD_*`, `MU_LAW`, `A_LAW`, `G723_*`, `GSM`, and
/// anything unrecognized). Callers must treat [`None`] as "unknown", never
/// as zero.
pub fn physical_width_bytes(format: &str) -> Option<u64> {
    match format {
        "S8" | "U8" => Some(1),
        "S16_LE" | "S16_BE" | "U16_LE" | "U16_BE" => Some(2),
        "S18_3LE" | "S18_3BE" | "S20_3LE" | "S20_3BE" | "S24_3LE" | "S24_3BE" => Some(3),
        "S24_LE" | "S24_BE" | "S32_LE" | "S32_BE" | "U32_LE" | "U32_BE" | "FLOAT_LE" | "FLOAT_BE" => Some(4),
        "FLOAT64_LE" | "FLOAT64_BE" => Some(8),
        _ => None,
    }
}

/// Nominal bits per sample in a linear PCM format, not its container width
/// or the converter's effective resolution. For float, this is the full
/// encoding width. Encoded and unrecognized formats return [`None`].
pub fn format_bit_depth(format: &str) -> Option<u8> {
    match format {
        "S8" | "U8" => Some(8),
        "S16_LE" | "S16_BE" | "U16_LE" | "U16_BE" => Some(16),
        "S18_3LE" | "S18_3BE" | "U18_3LE" | "U18_3BE" => Some(18),
        "S20_LE" | "S20_BE" | "U20_LE" | "U20_BE" | "S20_3LE" | "S20_3BE" | "U20_3LE" | "U20_3BE" => Some(20),
        "S24_LE" | "S24_BE" | "U24_LE" | "U24_BE" | "S24_3LE" | "S24_3BE" | "U24_3LE" | "U24_3BE" => Some(24),
        "S32_LE" | "S32_BE" | "U32_LE" | "U32_BE" | "FLOAT_LE" | "FLOAT_BE" => Some(32),
        "FLOAT64_LE" | "FLOAT64_BE" => Some(64),
        _ => None,
    }
}

/// Nominal PCM bytes per millisecond for a configured stream:
/// `rate_hz × channels × [`physical_width_bytes`] ÷ 1000`.
///
/// This is a demand figure calculated from the active hardware parameters —
/// the README's "nominal PCM" — not a measurement of bus traffic and not the
/// endpoint's `wMaxPacketSize` ceiling. Returns [`None`] when the format's
/// physical width is unknown.
pub fn nominal_bytes_per_ms(rate_hz: u32, channels: u32, format: &str) -> Option<f64> {
    Some((rate_hz as f64 * channels as f64 * physical_width_bytes(format)? as f64) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_uses_the_encoding_not_its_container() {
        assert_eq!(format_bit_depth("S24_LE"), Some(24));
        assert_eq!(format_bit_depth("S24_3LE"), Some(24));
        assert_eq!(format_bit_depth("S20_3BE"), Some(20));
        assert_eq!(format_bit_depth("FLOAT_LE"), Some(32));
        assert_eq!(format_bit_depth("DSD_U32_BE"), None);
        assert_eq!(format_bit_depth("IEC958_SUBFRAME_LE"), None);
    }

    #[test]
    fn widths_follow_transport_subslots() {
        assert_eq!(physical_width_bytes("S8"), Some(1));
        assert_eq!(physical_width_bytes("U8"), Some(1));
        assert_eq!(physical_width_bytes("S16_LE"), Some(2));
        assert_eq!(physical_width_bytes("S16_BE"), Some(2));
        assert_eq!(physical_width_bytes("S18_3LE"), Some(3));
        assert_eq!(physical_width_bytes("S20_3BE"), Some(3));
        assert_eq!(physical_width_bytes("S24_3LE"), Some(3));
        assert_eq!(physical_width_bytes("S24_LE"), Some(4));
        assert_eq!(physical_width_bytes("S24_BE"), Some(4));
        assert_eq!(physical_width_bytes("S32_LE"), Some(4));
        assert_eq!(physical_width_bytes("FLOAT_LE"), Some(4));
        assert_eq!(physical_width_bytes("FLOAT64_BE"), Some(8));
    }

    #[test]
    fn unknown_physical_widths_are_none() {
        assert_eq!(physical_width_bytes("IEC958_SUBFRAME_LE"), None);
        assert_eq!(physical_width_bytes("IEC958_SUBFRAME_BE"), None);
        assert_eq!(physical_width_bytes("DSD_U16_LE"), None);
        assert_eq!(physical_width_bytes("DSD_U32_BE"), None);
        assert_eq!(physical_width_bytes("MU_LAW"), None);
        assert_eq!(physical_width_bytes("A_LAW"), None);
        assert_eq!(physical_width_bytes("G723_24"), None);
        assert_eq!(physical_width_bytes("G723_40"), None);
        assert_eq!(physical_width_bytes("GSM"), None);
        assert_eq!(physical_width_bytes("S24"), None);
        assert_eq!(physical_width_bytes(""), None);
        assert_eq!(physical_width_bytes("TOTALLY_MADE_UP"), None);
    }

    #[test]
    fn nominal_bytes_per_ms_matches_readme_examples() {
        // README: 48 kHz x 2 channels x 3 bytes = 288 bytes/ms nominal PCM.
        assert_eq!(nominal_bytes_per_ms(48_000, 2, "S24_3LE"), Some(288.0));
        // Same hardware rate and channels at 96 kHz doubles the figure.
        assert_eq!(nominal_bytes_per_ms(96_000, 2, "S24_3LE"), Some(576.0));
        // S24_LE carries 4-byte subslots, so the same audio is 384 bytes/ms.
        assert_eq!(nominal_bytes_per_ms(48_000, 2, "S24_LE"), Some(384.0));
        // 16-bit stereo: 48000 x 2 x 2 / 1000.
        assert_eq!(nominal_bytes_per_ms(48_000, 2, "S16_LE"), Some(192.0));
        // Unknown width yields None, never a fabricated number.
        assert_eq!(nominal_bytes_per_ms(48_000, 2, "DSD_U16_LE"), None);
    }
}
