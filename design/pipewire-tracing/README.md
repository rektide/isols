---
type: DesignGuide
title: Which part of combine took time?
description: Three observation points, the evidence for each, and the next experiment before a new combine implementation.
resource: /design/pipewire-tracing/README.md
status: experimental
generated: { by: "model:openai/gpt-6.2-astra", at: 2026-11-24 }
sources:
  - { resource: "opencode://ses_df49096ebffePMRJpFSL1zRxHl", title: "Integrate native Profiler capture, upstream C investigation and tracing deployment boundaries" }
  - { resource: "opencode://ses_df4902fefffeew6yx2luQp6zj1", title: "Locate 5.1 router lineage for the compfuzor partner and investigate isolated upstream C hosting" }
  - { resource: "opencode://ses_df4902fedffezt01x3b634oEQc", title: "Compfuzor domain partner, primed with router scout findings" }
  - { resource: "opencode://ses_df4902fddffeS4GY7TuQskg8PQ", title: "Tracing domain partner, layer and clock investigation" }
  - { resource: /app/pw-observe/README.md, title: "Runnable observer, measured intervals and Tracy compatibility" }
---

# Which part of combine took time?

Start with [the graph capture](../../app/pw-observe/README.md). It already answers a useful question on the installed system: a particular output stream can wait longer than the combine sink takes to process the whole activation. To explain **why**, observe the code that owns the decision:

| Question | Measure here | Interpretation |
| --- | --- | --- |
| When was each node runnable, and when did it finish? | Native Profiler, one driver and its followers | Graph stamps, node IDs, quantum, xruns. Can be sampled after the fact by an external observer. |
| Did combine copy, encounter an empty target buffer, or change compensation? | Upstream `module-combine-stream.c`, in the process hosting the module | Callback branches and per-target work. An observer-process span cannot reconstruct these. |
| Is collecting/serializing the measurements itself slow? | `tracing` in `isols-pw-observe` | Receipt-time spans. Select the subscriber at launch with `--trace` / `ISOLS_TRACE`. |

## The first comparison I'd make

The [external C module experiment](../../audio/combine-lab/README.md) now supplies a working two-target fixture. Its saved trace contains 141 `combine_input_process` callbacks and 282 successful `pw_stream_queue_buffer` calls in the per-target branch. This confirms the probe placement on a private dummy-clock graph. It leaves questions about independent hardware clocks and real-time overhead open.

The [compfuzor inventory and verified live routes](compfuzor-audio0.gpt62sh.md) give us a reference graph: PCI line-in drives `pw-loopback → combine_sink`, whose five stereo playback streams have public links to their hardware sinks. `hex` is in another driver group. The surround router is staged, not in that path. Use `pw-dump` alongside a capture to establish links; overlapping bars alone don't establish a route.

Use a private combined sink with **two targets**. Keep an A run with probes disabled; in B enable the internal probes. Add a target after the graph is running, then remove it and continue capturing the remaining one. Identify targets by stable properties as well as transient node IDs. Record branch counts (empty input, empty target, successful queue/trigger), intended vs applied delay in samples, graph quantum, wait/process intervals and xrun **deltas**. A probe that merely sits around a callback cannot tell you which branch was taken. Use an asymmetric known signal if validating delivery: trace counts do not establish channel mapping or acoustic synchronization.

This is a better precursor to a new router than choosing a plugin API first. A SPA node can implement bounded sample mapping/copy/delay; discovering devices, creating streams to independent sinks, following hotplug and choosing clocks are different responsibilities. Start the external and SPA hosts with the same six-channel identity/remap test, then introduce unequal output clocks and queue shortages. Decide which policy to share after both hosts can demonstrate it.

## The tracing abstraction

Applications call one setup function and otherwise emit ordinary `tracing` spans. The [launch adapter](../../observation/tracing/src/lib.rs) has already exercised this with stderr and Tracy; the [backend research](tracing-backends0.gpt62sh.md) explains which additional layers own a file or network exporter and must be flushed. Keep a backend selected for the process lifetime for now. Runtime control should first mean **changing a validated filter**, with a generation and a way to read back the active policy. OpAMP can later offer a config to that same local interface and report whether it applied. It doesn't transport graph events or install probes into C.

## Return to the domain partners

- **Compfuzor / deployment:** `ses_df4902fedffezt01x3b634oEQc`. The scout at `ses_df4902fefffeew6yx2luQp6zj1` located `pw-surround.etc.pb` (raw JS/shell), `pw-surrounded.src.pb` (installs the standalone TypeScript port), and `~/s/pw-surrounded` (GitHub `rektide`, Tangled `jauntywunderkind.bsky.social`). Those are a filter-chain and explicit graph wiring; they are not interchangeable with the combine-stream module. The scout's source revisions were relayed to this partner.
- **Tracing layers, capture compatibility and lifecycle:** `ses_df4902fddffeS4GY7TuQskg8PQ`. Start with the [layer investigation](tracing-backends0.gpt62sh.md) and the [working collector commands](../../app/pw-observe/README.md#profile-the-observer-itself).
