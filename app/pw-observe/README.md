---
type: UsageGuide
title: Watch combine and loopback over time
description: Capture native PipeWire activations, read timing intervals, and inspect negotiated audio device formats.
resource: /app/pw-observe/README.md
status: experimental
generated: { by: "model:openai/gpt-6.2-astra", at: 2026-11-24 }
sources:
  - { resource: "opencode://ses_deb3c408bffegbwNM54kKtkdHQ", title: "Read-only device-format snapshot from native PipeWire node parameters" }
  - { resource: "opencode://ses_df49096ebffePMRJpFSL1zRxHl", title: "Profiler consumer, real combine and loopback captures, Perfetto import and wire-82 Tracy attach" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/modules/module-profiler.c, title: "Source of graph clock, driver and follower measurement blocks" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/modules/module-combine-stream.c, title: "Upstream C sink fan-out, source mixing, delay compensation and stream management" }
  - { resource: "file:///home/rektide/src/pipewire-native-rs-node/pipewire/src/proxy/profiler.rs", title: "Typed borrowed graph samples from the experimental native library" }
---

# Watch combine and loopback over time

For intermittent audible slips during normal playback, start with [the continuous watcher and heard marks](WATCH.md). PipeWire already logs ALSA follower resyncs; a user-service monitor adds graph context around them.

**Which node waited, which node ran, and for how long?** `isols-pw-observe` binds the existing PipeWire Profiler and records its node measurements. It creates no audio nodes, captures no PCM and does not reconfigure or restart PipeWire. Binding the interface does ask the daemon to collect profiler samples.

From the `isols` root, with `../pipewire-native-rs-node` alongside it:

```sh
cargo build --release --locked --manifest-path app/pw-observe/Cargo.toml
obs=app/pw-observe/target/release/isols-pw-observe
"$obs" --node combine --seconds 5 --format perfetto > combine.json
```

The [library-side consumer account](file:///home/rektide/src/pipewire-native-rs-node/doc/consumer/isols.md) records the tested native API and startup/error-handling details. The separate manifest keeps the USB CLI build independent of this experimental checkout.

Open `combine.json` in **Perfetto → Open trace file**. Or, with Tracy's Chrome importer installed:

```sh
tracy-import-chrome combine.json combine.tracy
tracy-profiler combine.tracy
```

Zoom in on one quantum. Each row is a PipeWire node. `wait` starts at signal and ends at wakeup; `process` starts at wakeup and ends at finish. A long `wait` suggests looking at scheduling; a long `process` tells you which node's work to investigate. Neither measures time to the speaker. The `pid` and `tid` in this format are **graph driver and node IDs**, not Linux tasks. Raw times come from PipeWire's `CLOCK_MONOTONIC` stamps, not from when the observer received the message.

```sh
"$obs" --node loopback --seconds 5 > loopback.jsonl
"$obs" --node combine --seconds 2 | jq -c 'select(.node_name == "combine_sink") | {cycle, quantum, rate_denom, wait_ns, busy_ns, node_xruns}'
```

`--node` matches a literal substring of `node.name`, including auto-generated stream names. Use `pw-top` to find a running node, or `--node ''` for all nodes in the reported graphs. `PIPEWIRE_REMOTE` selects a different socket; leave it unset for the default. Requires PipeWire's profiler module and permission to bind it. An idle graph, a missing interface and a connection failure aren't evidence of zero processing: the command exits nonzero with a diagnostic. Use a finite `--seconds` so the Perfetto document closes normally. If you want streaming or interruptible capture, prefer JSONL. Output failure is an error.

To see which hardware each stream was linked to, capture a registry snapshot from the same remote alongside a short window and run the [branch summary](examples/branches.jq):

```sh
pw-dump > registry.json
"$obs" --seconds 2 > combine.jsonl
jq -cs --slurpfile dump registry.json -f app/pw-observe/examples/branches.jq combine.jsonl
```

The summary matches node ID and name and reports median wait/process in µs. `active_downstream_at_snapshot` describes visible links at snapshot time. Combine's internal fan-out isn't one of those links, and this join doesn't track a later hotplug.

### Inspect device sample rate and bit depth

```sh
"$obs" --devices
"$obs" --devices --node X-Fi | jq -c '{description, direction, format, bit_depth, rate_hz, channels}'
```

`--devices` is a one-shot JSONL snapshot, independent of the Profiler and `--watch`. It emits one `device_format` row per visible device-backed audio sink or source (a node with `device.id`, excluding virtual nodes). It defaults to all such nodes; `--node` narrows by literal node-name substring. No matches produce no rows. Use `node_id` and `node_name` to compare with graph timing from the same PipeWire remote; `object_serial` distinguishes node lifetimes when IDs are reused.

`format`, `rate_hz`, and `channels` come from the node’s current raw-audio `Format` parameter, not its `EnumFormat` capabilities, the graph rate, or the playback application's input format. Unavailable values are `null`, for example when a suspended node has no format. `bit_depth` describes the negotiated sample encoding: `S24_32LE` reports **24**, despite its 32-bit container; `F32LE` reports **32-bit float**, not 32 bits of integer precision. This is not a measurement of converter resolution or a guarantee of the hardware's wire format.

### Read a sample

JSONL is one observation per matching node per graph sample. `clock_ns`, `cycle`, `quantum` and `rate_num / rate_denom` describe the driver clock. For example, 256 frames at 1/48000 seconds per frame gives a **5.33 ms** cycle. `signal_ns`, `awake_ns` and `finish_ns` are the node's own stamps. `wait_ns` and `busy_ns` are differences; `null` means the necessary stamps are zero, incomplete or out of order. `node_xruns` and `driver_xruns` are cumulative counts. Compare within the same node lifetime. Async follower stamps can refer to the preceding cycle. Profiler samples can be batched, skipped or repeat an activation. JSONL preserves repeats; the viewer omits consecutive duplicate intervals. One long wall-time interval is not a measurement of exclusive CPU time.

**Example from the live 1.6.9 graph:** in one two-second run `combine_sink` and five output streams each appeared in 372 graph samples. The sink had median wait **2.87 µs** and median process **11.65 µs**. The FiiO output stream had median wait **18.38 µs** and process **1.57 µs**. No matched node's xrun counter increased during that window. These are two different nodes in the same graph, not two processing steps to add for end-to-end latency. A separate loopback capture showed both input and output tracks. This is a worked reading of one window, not a baseline for another host.

### Profile the observer itself

[isols-tracing](../../observation/tracing/src/lib.rs) is the first reusable piece of the launch policy: a binary flattens `TraceArgs` into Clap and calls `install()` before starting workers. Its dependency on `tracing-tracy` is feature-gated. The observer ships that feature by default; `--no-default-features` at build time removes it. CLI wins over environment, then the default is `off`. JSONL/Perfetto graph output remains on stdout in all cases.

```sh
ISOLS_TRACE=stderr "$obs" --seconds 1 > graph.jsonl
TRACY_PORT=38491 "$obs" --trace tracy --seconds 20 > graph.jsonl
# During the second command, in another terminal, run this collector from Tracy v0.14.1:
tracy-capture -a 127.0.0.1 -p 38491 -s 3 -o observer.tracy
```

The `observer.profile_sample` zone is time spent handling and writing a delivered graph sample **in the Rust observer**. Turning it on does not instrument the C module. Rust's locked `tracing-tracy 0.12.0` bundles Tracy **0.14.1, wire 82**. The installed 0.15.0 collector uses wire 83; it can import the graph JSON offline, but it cannot live-attach to this Rust client. A matching v0.14.1 collector on localhost saved a 2.09-second trace with **1,176** observer zones. Tracy-capable `off` and `stderr` runs showed no listener on the selected port. The [backend investigation](../../design/pipewire-tracing/tracing-backends0.gpt62sh.md) covers feature and lifecycle details, runtime filtering and the path to OpAMP.

### Inside combine

Open the saved internal trace with `tracy-profiler .test-agent/combine/evidence/combine-lab.tracy`, or run `audio/combine-lab/test/run` from the repository root to make one. The [C combine lab](../../audio/combine-lab/README.md) runs the upstream 1.6.9 module in an external process on a private graph. In its two-target run, Tracy recorded **141 sink callbacks and 282 successful target buffer queues**. Expand `combine-lab.combine_process` to see each `target_emit` and its nested `target_queue_ok`. This C lab uses matching 0.15.0 tools independently of the Rust observer's 0.14.1 live protocol.

For the sink case, the upstream C callback `combine_input_process` drains the combine input, keeps the latest buffer, then visits each target stream. It dequeues a playback buffer, copies/remaps channels through the delay buffer, queues it, and triggers the target. Shortage paths skip work; a changed delay can signal a main-loop update. The graph track shows the enclosing node activation, not those decisions. The source case calls a different function, `combine_output_process`, which can mix overlapping channels. Choose the matching callback before adding a probe.

An external process can host the existing PipeWire **module**; that isn't a SPA factory. For an eventual external + SPA implementation, start with the same deterministic six-channel signal and channel map through each host adapter. Compare samples, channel order, buffer recycling and stop/resume. Next add a second target, a missing target buffer, a clock/quantum change and disconnect/rejoin. Keep discovery, hotplug and device policy outside the reusable sample kernel. The [experimental library](file:///home/rektide/src/pipewire-native-rs-node/README.md) already proves fixed matched-bus transforms in both host forms; that evidence does not cover arbitrary fan-out to independently clocked devices.

See [the comparison to run next](../../design/pipewire-tracing/README.md) and [the local audio routing inventory](../../design/pipewire-tracing/compfuzor-audio0.gpt62sh.md) for the live stereo graph, the staged 5.1 filter-chain, its standalone checkout and the playbooks that deploy them.
