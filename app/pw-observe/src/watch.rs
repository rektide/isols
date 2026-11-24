use pipewire_native::proxy::profiler::{NodeSample, ProfilerSample};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Write},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WINDOW: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_secs(30);
const MAX_GRAPHS: usize = 64;
const MAX_NODES: usize = 128;
// journald's default stream line limit is 48 KiB. Keep a whole incident a
// single JSON message even if a very busy graph exceeds our detail budget.
const DETAIL_BYTES: usize = 32 * 1024;

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn parse_load(pressure: &str, load: &str) -> (Option<f64>, Option<f64>) {
    let psi = pressure.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next()? == "some")
            .then(|| fields.find_map(|field| field.strip_prefix("avg10=")?.parse::<f64>().ok().filter(|v| v.is_finite())))
            .flatten()
    });
    let load1 = load.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
    (psi, load1)
}

fn load_context() -> Value {
    let pressure = std::fs::read_to_string("/proc/pressure/cpu").unwrap_or_default();
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let (psi, load1) = parse_load(&pressure, &load);
    json!({"cpu_psi_some_avg10_percent":psi,"load1_runnable_or_uninterruptible_tasks":load1})
}

#[derive(Default)]
struct NodeState {
    name: String,
    xruns: Option<u32>,
    signal: u64,
}
struct GraphState {
    name: String,
    counter: i64,
    clock_ns: u64,
    xruns: u32,
    quantum: (u64, u32, u32),
    nodes: HashMap<u32, NodeState>,
    last_seen: Instant,
}
#[derive(Default)]
struct Pending {
    observations: u64,
    details: Vec<Value>,
    omitted: u64,
    bytes: usize,
}

pub(super) struct Watch<W> {
    out: W,
    filter: String,
    graphs: HashMap<u32, GraphState>,
    pending: HashMap<u32, Pending>,
    window: Instant,
    heartbeat: Instant,
    samples: u64,
    matching: u64,
    last_counts: (u64, u64),
    dropped_graphs: u64,
}
impl<W: Write> Watch<W> {
    pub fn new(out: W, filter: String) -> io::Result<Self> {
        let now = Instant::now();
        let mut w = Self {
            out,
            filter,
            graphs: HashMap::new(),
            pending: HashMap::new(),
            window: now,
            heartbeat: now,
            samples: 0,
            matching: 0,
            last_counts: (0, 0),
            dropped_graphs: 0,
        };
        w.write(json!({"schema":1,"event":"start","unix_ms":unix_ms(),"node_filter":w.filter,"window_ms":1000,"heartbeat_ms":30000,"large_fraction":0.5}))?;
        Ok(w)
    }
    fn write(&mut self, value: Value) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, &value)?;
        self.out.write_all(b"\n")?;
        self.out.flush()
    }
    pub fn sample(&mut self, s: &ProfilerSample<'_>) -> io::Result<()> {
        self.samples += 1;
        if !s.driver.name.contains(&self.filter) && !s.followers.iter().any(|n| n.name.contains(&self.filter)) {
            self.graphs.remove(&s.driver.id);
            return Ok(());
        }
        self.matching += 1;
        let now = Instant::now();
        let id = s.driver.id;
        if !self.graphs.contains_key(&id) && self.graphs.len() >= MAX_GRAPHS {
            self.dropped_graphs += 1;
            return Ok(());
        }
        let q = (s.driver_clock.duration, s.driver_clock.rate.num, s.driver_clock.rate.denom);
        let graph = self.graphs.entry(id).or_insert_with(|| GraphState {
            name: s.driver.name.to_owned(),
            counter: s.info.counter,
            clock_ns: s.driver_clock.nsec,
            xruns: s.info.xrun_count,
            quantum: q,
            nodes: HashMap::new(),
            last_seen: now,
        });
        // Reuse after inactivity, changed identity, backward/repeated clock or counter resets
        // starts a new baseline. Repeated samples still update neither counters nor intervals.
        let continuous = graph.name == s.driver.name
            && s.info.counter > graph.counter
            && s.driver_clock.nsec > graph.clock_ns
            && s.driver_clock.nsec - graph.clock_ns <= 2_000_000_000
            && now.duration_since(graph.last_seen) <= Duration::from_secs(2);
        let repeated = graph.name == s.driver.name && s.info.counter == graph.counter && s.driver_clock.nsec == graph.clock_ns;
        if !continuous && !repeated {
            graph.nodes.clear();
        }
        let mut changes = Vec::new();
        if continuous {
            if s.info.xrun_count > graph.xruns {
                changes.push(json!({"kind":"driver_xrun","previous":graph.xruns,"current":s.info.xrun_count,"delta":s.info.xrun_count-graph.xruns}));
            }
            if q != graph.quantum {
                changes.push(json!({"kind":"quantum_rate","previous":{"quantum":graph.quantum.0,"rate_num":graph.quantum.1,"rate_denom":graph.quantum.2},"current":{"quantum":q.0,"rate_num":q.1,"rate_denom":q.2}}));
            }
        }
        let quantum_ns = if q.0 > 0 && q.1 > 0 && q.2 > 0 {
            Some(q.0 as f64 * q.1 as f64 * 1e9 / q.2 as f64)
        } else {
            None
        };
        let nodes = std::iter::once((&s.driver, false)).chain(s.followers.iter().map(|f| (&f.node_sample, f.async_)));
        let mut seen = Vec::new();
        for (n, asynchronous) in nodes {
            let selected = n.name.contains(&self.filter);
            let hardware = n.name.starts_with("alsa_input.") || n.name.starts_with("alsa_output.");
            if !selected && !hardware {
                continue;
            }
            if !graph.nodes.contains_key(&n.id) && graph.nodes.len() >= MAX_NODES {
                continue;
            }
            seen.push(n.id);
            let state = graph.nodes.entry(n.id).or_default();
            let same = state.name == n.name;
            let xrun = (n.xrun_count != u32::MAX).then_some(n.xrun_count);
            let delta = if continuous && same {
                xrun.zip(state.xruns).and_then(|(v, p)| v.checked_sub(p)).filter(|v| *v > 0)
            } else {
                None
            };
            let wait = (n.signal_time_ns > 0).then(|| n.awake_time_ns.checked_sub(n.signal_time_ns)).flatten();
            let busy = wait.and_then(|_| n.finish_time_ns.checked_sub(n.awake_time_ns));
            let large = |v: Option<u64>| v.zip(quantum_ns).is_some_and(|(v, q)| v as f64 >= q * 0.5);
            if continuous && same && n.signal_time_ns != state.signal && (delta.is_some() || large(wait) || large(busy)) {
                changes.push(node_change(n, asynchronous, selected, hardware, delta, (wait, busy), quantum_ns));
            } else if let Some(delta) = delta {
                changes.push(node_change(n, asynchronous, selected, hardware, Some(delta), (wait, busy), quantum_ns));
            }
            if !same {
                n.name.clone_into(&mut state.name);
            }
            state.xruns = xrun;
            state.signal = n.signal_time_ns;
        }
        graph.nodes.retain(|id, _| seen.contains(id));
        if graph.name != s.driver.name {
            s.driver.name.clone_into(&mut graph.name);
        }
        graph.counter = s.info.counter;
        graph.clock_ns = s.driver_clock.nsec;
        graph.xruns = s.info.xrun_count;
        graph.quantum = q;
        graph.last_seen = now;
        if !changes.is_empty() {
            let p = self.pending.entry(id).or_default();
            p.observations += 1;
            if p.details.len() >= 16 || p.bytes >= DETAIL_BYTES {
                p.omitted += 1;
                return Ok(());
            }
            let context: Vec<Value> = std::iter::once((&s.driver, false))
                .chain(s.followers.iter().map(|f| (&f.node_sample, f.async_)))
                .filter(|(n, _)| n.name.contains(&self.filter) || n.name.starts_with("alsa_input.") || n.name.starts_with("alsa_output."))
                .take(MAX_NODES)
                .map(|(n, asynchronous)| {
                    let wait = (n.signal_time_ns > 0).then(|| n.awake_time_ns.checked_sub(n.signal_time_ns)).flatten();
                    let busy = wait.and_then(|_| n.finish_time_ns.checked_sub(n.awake_time_ns));
                    node_change(
                        n,
                        asynchronous,
                        n.name.contains(&self.filter),
                        n.name.starts_with("alsa_input.") || n.name.starts_with("alsa_output."),
                        None,
                        (wait, busy),
                        quantum_ns,
                    )
                })
                .collect();
            let clocks: Vec<Value> = s.follower_clocks.iter().take(MAX_NODES).map(|c| json!({"id":c.id,"name":c.name,"clock_ns":c.nsec,"delay":c.delay,"rate_num":c.rate.num,"rate_denom":c.rate.denom,"rate_diff":c.rate_diff})).collect();
            let mut detail = json!({"unix_ms":unix_ms(),"driver_id":id,"driver_name":s.driver.name,"sample":s.info.counter,"cycle":s.driver_clock.cycle,"clock_ns":s.driver_clock.nsec,"quantum":q.0,"rate_num":q.1,"rate_denom":q.2,"quantum_ns":quantum_ns,"changes":changes,"nodes":context,"follower_clocks":clocks});
            let mut size = serde_json::to_vec(&detail)?.len() + 1;
            if size > DETAIL_BYTES {
                let obj = detail.as_object_mut().expect("object literal");
                obj.remove("nodes");
                obj.remove("follower_clocks");
                obj.insert("context_omitted".into(), true.into());
                size = serde_json::to_vec(&detail)?.len() + 1;
            }
            if size <= DETAIL_BYTES - p.bytes {
                p.bytes += size;
                p.details.push(detail);
            } else {
                p.bytes = DETAIL_BYTES;
                p.omitted += 1;
            }
        }
        Ok(())
    }
    pub fn tick(&mut self) -> io::Result<()> {
        let now = Instant::now();
        if now.duration_since(self.window) >= WINDOW {
            self.flush_pending()?;
            self.window = now;
        }
        if now.duration_since(self.heartbeat) >= HEARTBEAT {
            let recent = self.matching - self.last_counts.1;
            let all = self.samples - self.last_counts.0;
            let coverage = if recent > 0 {
                "matched"
            } else if all > 0 {
                "no_matching_graph_samples"
            } else {
                "no_profiler_samples"
            };
            self.write(json!({"schema":1,"event":"heartbeat","unix_ms":unix_ms(),"coverage":coverage,"matching_since_heartbeat":recent,"samples_since_heartbeat":all,"samples":self.samples,"matching_graph_samples":self.matching,"tracked_graphs":self.graphs.len(),"dropped_graph_samples":self.dropped_graphs,"load":load_context()}))?;
            self.last_counts = (self.samples, self.matching);
            self.heartbeat = now;
        }
        self.graphs.retain(|_, g| now.duration_since(g.last_seen) < HEARTBEAT);
        Ok(())
    }
    fn flush_pending(&mut self) -> io::Result<()> {
        let pending = std::mem::take(&mut self.pending);
        let load = (!pending.is_empty()).then(load_context);
        for (driver_id, p) in pending {
            self.write(json!({"schema":1,"event":"incidents","unix_ms":unix_ms(),"driver_id":driver_id,"observations":p.observations,"omitted":p.omitted,"details":p.details,"load":load}))?;
        }
        Ok(())
    }
    pub fn finish(&mut self) -> io::Result<()> {
        self.flush_pending()?;
        self.write(json!({"schema":1,"event":"stop","unix_ms":unix_ms(),"samples":self.samples,"matching_graph_samples":self.matching,"dropped_graph_samples":self.dropped_graphs}))
    }
}
fn node_change(
    n: &NodeSample<'_>,
    asynchronous: bool,
    selected: bool,
    hardware: bool,
    delta: Option<u32>,
    timing: (Option<u64>, Option<u64>),
    quantum_ns: Option<f64>,
) -> Value {
    json!({"kind":"node","node_id":n.id,"node_name":n.name,"selected":selected,"hardware_name_heuristic":hardware,"asynchronous":asynchronous,"status":n.status,"node_xruns":(n.xrun_count != u32::MAX).then_some(n.xrun_count),"xrun_delta":delta,"signal_ns":n.signal_time_ns,"awake_ns":n.awake_time_ns,"finish_ns":n.finish_time_ns,"wait_ns":timing.0,"busy_ns":timing.1,"quantum_ns":quantum_ns})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::tests::{graph, node};
    use pipewire_native::proxy::profiler::FollowerNodeSample;

    fn rows(w: &Watch<Vec<u8>>) -> Vec<Value> {
        serde_json::Deserializer::from_slice(&w.out).into_iter().collect::<Result<_, _>>().unwrap()
    }
    fn advance(s: &mut ProfilerSample<'_>) {
        s.info.counter += 1;
        s.driver_clock.nsec += 5_000_000;
        s.driver_clock.cycle += 1;
    }
    #[test]
    fn linux_load_parser_tolerates_missing_or_malformed_inputs() {
        assert_eq!(
            parse_load("some avg10=12.34 avg60=1.0 total=2\nfull avg10=0.0", "3.25 2.0 1.0 1/42 123"),
            (Some(12.34), Some(3.25))
        );
        assert_eq!(parse_load("full avg10=5.0", ""), (None, None));
        assert_eq!(parse_load("some avg10=NaN", "inf"), (None, None));
    }
    #[test]
    fn selects_graph_baselines_and_reports_hardware_and_driver() {
        let mut followers = [
            FollowerNodeSample {
                node_sample: node("combine", 23),
                async_: true,
            },
            FollowerNodeSample {
                node_sample: node("alsa_output.usb", 24),
                async_: false,
            },
        ];
        followers[1].xrun_count = 2;
        let mut w = Watch::new(Vec::new(), "combine".into()).unwrap();
        let unrelated = graph(&[]);
        w.sample(&unrelated).unwrap();
        let mut s = graph(&followers);
        w.sample(&s).unwrap();
        advance(&mut s);
        s.info.xrun_count += 1;
        s.driver_clock.duration = 128;
        w.sample(&s).unwrap();
        w.finish().unwrap();
        let r = rows(&w);
        assert_eq!(r.len(), 3);
        assert_eq!(r[1]["event"], "incidents");
        assert_eq!(r[1]["observations"], 1);
        assert_eq!(r[1]["details"][0]["changes"][0]["kind"], "driver_xrun");
        assert_eq!(r[1]["details"][0]["changes"][1]["kind"], "quantum_rate");
        assert_eq!(r[2]["matching_graph_samples"], 2);
    }
    #[test]
    fn large_intervals_and_xruns_are_coalesced_and_repeats_deduplicated() {
        let mut followers = [
            FollowerNodeSample {
                node_sample: node("combine", 23),
                async_: true,
            },
            FollowerNodeSample {
                node_sample: node("alsa_output.usb", 24),
                async_: false,
            },
        ];
        followers[1].xrun_count = 2;
        let mut w = Watch::new(Vec::new(), "combine".into()).unwrap();
        w.sample(&graph(&followers)).unwrap();
        followers[1].xrun_count = 3;
        followers[1].signal_time_ns += 10;
        followers[1].awake_time_ns = followers[1].signal_time_ns + 3_000_000;
        followers[1].finish_time_ns = followers[1].awake_time_ns + 500;
        let mut s = graph(&followers);
        advance(&mut s);
        w.sample(&s).unwrap();
        advance(&mut s);
        w.sample(&s).unwrap();
        w.finish().unwrap();
        let r = rows(&w);
        assert_eq!(r[1]["observations"], 1);
        let c = &r[1]["details"][0]["changes"][0];
        assert_eq!(c["node_id"], 24);
        assert_eq!(c["hardware_name_heuristic"], true);
        assert_eq!(c["xrun_delta"], 1);
        assert_eq!(c["wait_ns"], 3_000_000);
    }
    #[test]
    fn gaps_resets_invalid_quantum_and_counter_reset_are_not_incidents() {
        let followers = [FollowerNodeSample {
            node_sample: node("combine", 23),
            async_: false,
        }];
        let mut s = graph(&followers);
        let mut w = Watch::new(Vec::new(), "combine".into()).unwrap();
        w.sample(&s).unwrap();
        s.driver_clock.nsec += 3_000_000_000;
        s.info.counter += 1;
        s.info.xrun_count += 100;
        w.sample(&s).unwrap();
        s.info.counter = 0;
        s.info.xrun_count += 100;
        s.driver_clock.nsec += 5_000_000;
        w.sample(&s).unwrap();
        w.finish().unwrap();
        assert_eq!(rows(&w).len(), 2);
    }
    #[test]
    fn returning_node_is_rebaselined_and_invalid_quantum_cannot_trigger_large() {
        let mut followers = [FollowerNodeSample {
            node_sample: node("combine", 23),
            async_: false,
        }];
        followers[0].xrun_count = 1;
        let mut w = Watch::new(Vec::new(), "".into()).unwrap();
        let mut s = graph(&followers);
        s.driver_clock.duration = 0;
        w.sample(&s).unwrap();
        let mut missing = graph(&[]);
        missing.driver_clock.duration = 0;
        advance(&mut missing);
        w.sample(&missing).unwrap();
        followers[0].xrun_count = 99;
        followers[0].awake_time_ns += 10_000_000;
        followers[0].finish_time_ns = followers[0].awake_time_ns + 10_000_000;
        let mut back = graph(&followers);
        back.driver_clock.duration = 0;
        advance(&mut back);
        advance(&mut back);
        w.sample(&back).unwrap();
        advance(&mut back);
        w.sample(&back).unwrap();
        w.finish().unwrap();
        assert_eq!(rows(&w).len(), 2);
    }
    #[test]
    fn idle_heartbeat_and_bounded_incident_details() {
        let followers = [FollowerNodeSample {
            node_sample: node("combine", 23),
            async_: false,
        }];
        let mut s = graph(&followers);
        let mut w = Watch::new(Vec::new(), "combine".into()).unwrap();
        w.sample(&s).unwrap();
        for _ in 0..25 {
            advance(&mut s);
            s.info.xrun_count += 1;
            w.sample(&s).unwrap();
        }
        w.heartbeat = Instant::now() - HEARTBEAT;
        w.window = Instant::now() - WINDOW;
        w.tick().unwrap();
        let r = rows(&w);
        assert_eq!(r[1]["observations"], 25);
        assert_eq!(r[1]["omitted"], 9);
        assert_eq!(r[1]["details"].as_array().unwrap().len(), 16);
        assert_eq!(r[2]["event"], "heartbeat");
        assert_eq!(r[2]["coverage"], "matched");
        w.sample(&graph(&[])).unwrap();
        w.heartbeat = Instant::now() - HEARTBEAT;
        w.tick().unwrap();
        let rows = rows(&w);
        assert_eq!(rows.last().unwrap()["coverage"], "no_matching_graph_samples");
    }
}
