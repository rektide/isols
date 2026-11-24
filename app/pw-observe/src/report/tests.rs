use super::*;
use pipewire_native::proxy::profiler::{ClockSample, DriverClockSample, FollowerNodeSample, SampleInfo};
use pipewire_native_spa::pod::types::Fraction;
use serde_json::Value;

// The graph clock intentionally differs from the follower's activation and
// from capture time. An async follower can report an earlier cycle.
pub(crate) fn graph<'a>(followers: &'a [FollowerNodeSample<'a>]) -> ProfilerSample<'a> {
    ProfilerSample {
        info: SampleInfo {
            counter: 10,
            xrun_count: 8,
            cpu_load_fast: 0.,
            cpu_load_medium: 0.,
            cpu_load_slow: 0.,
        },
        driver: node("driver", 7),
        driver_clock: DriverClockSample {
            flags: 0,
            state: 0,
            cycle: 17,
            clock_sample: ClockSample {
                id: 7,
                name: "clock",
                nsec: 4_000_000,
                rate: Fraction { num: 1, denom: 48000 },
                position: 512,
                duration: 256,
                delay: 0,
                rate_diff: 1.,
                next_nsec: 0,
                xrun_duration: 0,
            },
        },
        followers,
        follower_clocks: &[],
    }
}

pub(crate) fn node(name: &str, id: u32) -> NodeSample<'_> {
    NodeSample {
        id,
        name,
        signal_time_ns: 1_500_000,
        awake_time_ns: 1_502_500,
        finish_time_ns: 1_514_000,
        prev_signal_time_ns: 0,
        status: 3,
        latency: Fraction { num: 0, denom: 1 },
        xrun_count: u32::MAX,
    }
}

#[test]
fn graph_timeline_uses_node_stamps_and_skips_repeated_intervals() {
    let followers = [FollowerNodeSample {
        node_sample: node("output.combine", 23),
        async_: true,
    }];
    let mut s = graph(&followers);
    let mut report = Report::new(Format::Perfetto, Vec::new()).unwrap();
    report.sample(&s, "combine").unwrap();
    s.info.counter += 1;
    report.sample(&s, "combine").unwrap();
    report.finish().unwrap();
    let trace: Value = serde_json::from_slice(&report.out).unwrap();
    let events = trace["traceEvents"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["args"]["name"], "output.combine");
    let wait = &events[1];
    assert_eq!((&wait["pid"], &wait["tid"]), (&json!(7), &json!(23)));
    assert_eq!(wait["name"], "wait");
    assert_eq!(wait["ts"], 1500.0);
    assert_eq!(wait["dur"], 2.5);
    assert_eq!(events[2]["ts"], 1502.5);
    assert_eq!(events[2]["dur"], 11.5);
    assert_eq!(events[2]["args"]["async"], true);
}

#[test]
fn incomplete_activations_are_unknown_not_zero_or_unsigned_wraparound() {
    let mut s = graph(&[]);
    s.driver.awake_time_ns = 0;
    let mut report = Report::new(Format::Jsonl, Vec::new()).unwrap();
    report.sample(&s, "driver").unwrap();
    s.driver.awake_time_ns = s.driver.signal_time_ns;
    s.driver.finish_time_ns = s.driver.signal_time_ns - 1;
    report.sample(&s, "driver").unwrap();
    let rows: Vec<Value> = serde_json::Deserializer::from_slice(&report.out).into_iter().collect::<Result<_, _>>().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0]["wait_ns"].is_null() && rows[0]["busy_ns"].is_null());
    assert!(rows[0]["node_xruns"].is_null());
    assert_eq!(rows[0]["driver_xruns"], 8);
    assert_eq!(rows[1]["wait_ns"], 0);
    assert!(rows[1]["busy_ns"].is_null());
}
