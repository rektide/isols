//! Linux USB 2 periodic wire-time model.
//!
//! A faithful port of `usb_calc_bus_time()` from
//! `drivers/usb/core/hcd.c` and its constants in `include/linux/usb/hcd.h`
//! (kernel commit 4843f6873f7c, recorded in the project README): bit-time
//! estimates with truncating integer arithmetic, host and hub delays, and
//! the high-speed ceiling formulas. Nanoseconds stay integers here so the
//! estimates match the kernel's; conversion to averaged microseconds
//! happens in [`crate::report`].
//!
//! SuperSpeed and faster rates have no model in this library: links there
//! get payload-only lower bounds and unknown reservations.

/// Speeds with a Linux wire-time model in this library.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModeledSpeed {
    /// 1.5 Mb/s: interrupt only; isochronous is unsupported.
    Low,
    /// 12 Mb/s.
    Full,
    /// 480 Mb/s.
    High,
}

/// Tolerance for matching negotiated speeds against nominal rates.
pub const SPEED_EPS: f64 = 0.25;

/// Rates at and above this have no USB 2 split model; payload bounds only.
pub const SUPER_SPEED_MBPS: f64 = 5000.0;

const BW_HOST_DELAY_NS: u64 = 1_000;
const BW_HUB_LS_SETUP_NS: u64 = 333;
const USB2_HOST_DELAY_NS: u64 = 5;

/// Bit-stuffing estimate: 7/6 × 8 bits per payload byte, truncated like the
/// kernel's `BitTime` macro.
fn bit_time(byte_count: u64) -> u64 {
    7 * 8 * byte_count / 6
}

/// `usb_calc_bus_time(USB_SPEED_LOW, is_input, /* intr */, byte_count)`.
///
/// Nanoseconds for one low-speed interrupt transaction. Low-speed
/// isochronous does not exist; callers must not ask for it here.
pub fn low_speed_interrupt_ns(is_input: bool, byte_count: u64) -> u64 {
    let (scale, base) = if is_input { (67_667, 64_060) } else { (66_700, 64_107) };
    base + 2 * BW_HUB_LS_SETUP_NS + BW_HOST_DELAY_NS + (scale * (31 + 10 * bit_time(byte_count))) / 1_000
}

/// `usb_calc_bus_time(USB_SPEED_FULL, is_input, isoc, byte_count)`.
pub fn full_speed_ns(is_input: bool, isoc: bool, byte_count: u64) -> u64 {
    let payload = (8_354 * (31 + 10 * bit_time(byte_count))) / 1_000;
    if isoc {
        (if is_input { 7_268 } else { 6_265 }) + BW_HOST_DELAY_NS + payload
    } else {
        9_107 + BW_HOST_DELAY_NS + payload
    }
}

/// `usb_calc_bus_time(USB_SPEED_HIGH, _, isoc, byte_count)` via the
/// `HS_NSECS`/`HS_NSECS_ISO` ceilings.
pub fn high_speed_ns(isoc: bool, byte_count: u64) -> u64 {
    let overhead_bits = if isoc { 38 } else { 55 };
    (overhead_bits * 8 * 2_083 + 2_083 * (3 + bit_time(byte_count))) / 1_000 + USB2_HOST_DELAY_NS
}

/// Classify a negotiated speed for wire-time modeling. `None` for
/// SuperSpeed-and-faster or unrecognized rates: no model applies there.
pub fn modeled_speed(mbps: f64) -> Option<ModeledSpeed> {
    if (mbps - 1.5).abs() < SPEED_EPS {
        Some(ModeledSpeed::Low)
    } else if (mbps - 12.0).abs() < SPEED_EPS {
        Some(ModeledSpeed::Full)
    } else if (mbps - 480.0).abs() < SPEED_EPS {
        Some(ModeledSpeed::High)
    } else {
        None
    }
}

/// Whether the rate negotiates full or low speed.
pub fn is_full_or_low(mbps: f64) -> bool {
    (mbps - 12.0).abs() < SPEED_EPS || (mbps - 1.5).abs() < SPEED_EPS
}

/// Whether the rate negotiates high speed.
pub fn is_high_speed(mbps: f64) -> bool {
    (mbps - 480.0).abs() < SPEED_EPS
}

/// Periodic scheduling allowance as an average per 1 ms frame.
///
/// Full/low-speed buses reserve 90% of the 1 ms frame (`900 µs`,
/// `FRAME_TIME_MAX_USECS_ALLOC`); high-speed USB 2 reserves 100 µs per
/// 125 µs microframe, an 800 µs frame-average. SuperSpeed and unknown
/// speeds have no modeled allowance.
pub fn periodic_budget_us_per_frame(speed_mbps: Option<f64>) -> Option<f64> {
    match speed_mbps {
        Some(s) if is_high_speed(s) => Some(800.0),
        Some(s) if is_full_or_low(s) => Some(900.0),
        _ => None,
    }
}

/// Payload-only lower bound for one service interval, in microseconds:
/// payload bits over the link's bits-per-microsecond. At 480 Mb/s this is
/// the README's `582 × 8 / 480 = 9.7 µs`.
pub fn payload_us(byte_count: u32, speed_mbps: f64) -> f64 {
    (f64::from(byte_count) * 8.0) / speed_mbps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The README's worked example: full-speed ISO OUT, 582 B → 461,313 ns.
    #[test]
    fn full_speed_iso_out_matches_readme() {
        assert_eq!(bit_time(582), 5_432);
        assert_eq!(full_speed_ns(false, true, 582), 461_313);
    }

    #[test]
    fn full_speed_other_cases() {
        // ISO IN, 3 B feedback endpoint.
        assert_eq!(full_speed_ns(true, true, 3), 10_866);
        // Interrupt OUT, 64 B.
        assert_eq!(full_speed_ns(false, false, 64), 60_239);
        // Interrupt IN == interrupt OUT at full speed.
        assert_eq!(full_speed_ns(true, false, 64), 60_239);
    }

    #[test]
    fn low_speed_interrupt() {
        assert_eq!(low_speed_interrupt_ns(true, 8), 117_897);
        assert_eq!(low_speed_interrupt_ns(false, 8), 117_198);
        assert!(low_speed_interrupt_ns(true, 0) > 60_000);
    }

    #[test]
    fn high_speed_ceilings() {
        assert_eq!(high_speed_ns(true, 1_024), 20_551);
        assert_eq!(high_speed_ns(false, 1_024), 20_835);
        assert!(high_speed_ns(true, 582) < full_speed_ns(false, true, 582));
    }

    #[test]
    fn classifies_speeds() {
        assert_eq!(modeled_speed(1.5), Some(ModeledSpeed::Low));
        assert_eq!(modeled_speed(12.0), Some(ModeledSpeed::Full));
        assert_eq!(modeled_speed(480.0), Some(ModeledSpeed::High));
        assert_eq!(modeled_speed(5_000.0), None);
        assert_eq!(modeled_speed(10_000.0), None);
    }

    #[test]
    fn budgets_follow_speed() {
        assert_eq!(periodic_budget_us_per_frame(Some(12.0)), Some(900.0));
        assert_eq!(periodic_budget_us_per_frame(Some(1.5)), Some(900.0));
        assert_eq!(periodic_budget_us_per_frame(Some(480.0)), Some(800.0));
        assert_eq!(periodic_budget_us_per_frame(Some(5_000.0)), None);
        assert_eq!(periodic_budget_us_per_frame(None), None);
    }

    #[test]
    fn payload_bounds() {
        assert!((payload_us(582, 480.0) - 9.7).abs() < 1e-9);
        assert!((payload_us(3_072, 5_000.0) - 4.9152).abs() < 1e-9);
    }
}
