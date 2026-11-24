use super::Format;
use pipewire_native::proxy::profiler::{NodeSample, ProfilerSample};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{self, Write},
};

#[derive(Serialize)]
struct Activation<'a> {
    schema: u32,
    driver_id: u32,
    driver_name: &'a str,
    sample: i64,
    cycle: u32,
    clock_ns: u64,
    quantum: u64,
    rate_num: u32,
    rate_denom: u32,
    driver_xruns: u32,
    node_id: u32,
    node_name: &'a str,
    role: &'static str,
    asynchronous: bool,
    status: u32,
    node_xruns: Option<u32>,
    signal_ns: u64,
    awake_ns: u64,
    finish_ns: u64,
    wait_ns: Option<u64>,
    busy_ns: Option<u64>,
}

impl<'a> Activation<'a> {
    fn new(s: &ProfilerSample<'a>, n: &NodeSample<'a>, role: &'static str, asynchronous: bool) -> Self {
        let clock = &s.driver_clock;
        let (signal, awake, finish) = (n.signal_time_ns, n.awake_time_ns, n.finish_time_ns);
        // An absent or out-of-order stamp is not a zero-cost activation. For a
        // partially updated triple don't pair an old finish with a new signal.
        let wait = (signal > 0).then(|| awake.checked_sub(signal)).flatten();
        Self {
            schema: 1,
            driver_id: s.driver.id,
            driver_name: s.driver.name,
            sample: s.info.counter,
            cycle: clock.cycle,
            clock_ns: clock.nsec,
            quantum: clock.duration,
            rate_num: clock.rate.num,
            rate_denom: clock.rate.denom,
            driver_xruns: s.info.xrun_count,
            node_id: n.id,
            node_name: n.name,
            role,
            asynchronous,
            status: n.status,
            node_xruns: (n.xrun_count != u32::MAX).then_some(n.xrun_count),
            signal_ns: signal,
            awake_ns: awake,
            finish_ns: finish,
            wait_ns: wait,
            busy_ns: wait.and_then(|_| finish.checked_sub(awake)),
        }
    }
}

#[derive(Default)]
struct Track {
    name: String,
    // Successive profiler samples can describe the same activation.
    wait: Option<(u64, u64)>,
    busy: Option<(u64, u64)>,
}

pub(super) struct Report<W> {
    format: Format,
    out: W,
    first: bool,
    tracks: HashMap<(u32, u32), Track>,
    pub samples: u64,
    pub matches: u64,
}

impl<W: Write> Report<W> {
    pub fn new(format: Format, mut out: W) -> io::Result<Self> {
        if let Format::Perfetto = format {
            out.write_all(b"{\"traceEvents\":[\n")?;
        }
        Ok(Self {
            format,
            out,
            first: true,
            tracks: HashMap::new(),
            samples: 0,
            matches: 0,
        })
    }

    pub fn sample(&mut self, s: &ProfilerSample<'_>, filter: &str) -> io::Result<()> {
        self.samples += 1;
        let mut emit = |node: &NodeSample<'_>, role, asynchronous| {
            if node.name.contains(filter) {
                self.matches += 1;
                self.write_row(&Activation::new(s, node, role, asynchronous))?;
            }
            Ok::<_, io::Error>(())
        };
        emit(&s.driver, "driver", false)?;
        for f in s.followers {
            emit(f, "follower", f.async_)?;
        }
        Ok(())
    }

    fn event(&mut self, v: serde_json::Value) -> io::Result<()> {
        if !self.first {
            self.out.write_all(b",\n")?;
        }
        self.first = false;
        Ok(serde_json::to_writer(&mut self.out, &v)?)
    }

    fn write_row(&mut self, r: &Activation<'_>) -> io::Result<()> {
        match self.format {
            Format::Jsonl => {
                serde_json::to_writer(&mut self.out, r)?;
                self.out.write_all(b"\n")?;
            }
            Format::Perfetto => {
                let pid = r.driver_id;
                let tid = r.node_id;
                let track = self.tracks.entry((pid, tid)).or_default();
                let rename = track.name != r.node_name;
                if rename {
                    *track = Track {
                        name: r.node_name.to_owned(),
                        ..Track::default()
                    };
                }
                let mut changed = |name, start, duration: Option<u64>, wait| {
                    let slot = if wait { &mut track.wait } else { &mut track.busy };
                    let interval = (start, duration?);
                    if *slot == Some(interval) {
                        return None;
                    }
                    *slot = Some(interval);
                    Some((name, interval))
                };
                let wait = changed("wait", r.signal_ns, r.wait_ns, true);
                let busy = changed("process", r.awake_ns, r.busy_ns, false);
                if rename {
                    self.event(json!({"ph":"M","name":"thread_name","pid":pid,"tid":tid,"args":{"name":r.node_name}}))?;
                }
                for (name, (start, duration)) in [wait, busy].into_iter().flatten() {
                    self.event(json!({"ph":"X", "cat":"pipewire.activation", "pid":pid, "tid":tid,
                        "name":name, "ts":start as f64 / 1e3, "dur":duration as f64 / 1e3,
                        "args":{"node":r.node_name,"driver":r.driver_name,"cycle":r.cycle,"async":r.asynchronous,
                            "quantum":r.quantum,"rate_num":r.rate_num,"rate_denom":r.rate_denom,"node_xruns":r.node_xruns}}))?;
                }
            }
        }
        Ok(())
    }

    pub fn finish(&mut self) -> io::Result<()> {
        if let Format::Perfetto = self.format {
            self.out.write_all(b"\n]}\n")?;
        }
        self.out.flush()
    }
}
