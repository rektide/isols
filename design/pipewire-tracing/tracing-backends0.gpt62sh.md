---
type: ResearchNote
title: Tracing backends for the PipeWire observer
description: Separate graph time from observer profiling; pin compatible Tracy tooling and keep backend ownership at launch.
resource: /design/pipewire-tracing/tracing-backends0.gpt62sh.md
status: draft
generated:
  by: model:openai/gpt-6.2-sol#high
  at: 2026-11-24
sources:
  - resource: opencode://ses_df4902fddffeS4GY7TuQskg8PQ
    title: Archive-first backend, clock, launch policy and local precedent investigation
  - resource: /app/pw-observe/src/capture.rs
    title: Experimental Profiler listener on the observer main loop
  - resource: /app/pw-observe/src/report.rs
    title: Graph timing JSONL and Perfetto rendering
  - resource: /observation/tracing/src/lib.rs
    title: Experimental shared Clap arguments and process subscriber installation
  - resource: file:///home/rektide/src/pipewire-native-rs-node/pipewire/src/proxy/profiler.rs
    title: Profiler timing fields and observer API at 61924a094d46
  - resource: file:///home/rektide/src/pipewire-native-rs-node/.design/verification/tracing-delivery0.gpt6a.md
    title: Delivered off-native scoped tracing, writer and verification precedent
  - resource: https://docs.rs/crate/tracing-tracy/0.12.0/source/src/lib.rs
    title: Layer callbacks and process client startup, inspected in local Cargo source
  - resource: https://docs.rs/crate/tracy-client/0.19.0/source/src/state.rs
    title: Manual lifetime and lack of safe shared shutdown, inspected locally
  - resource: https://docs.rs/crate/tracy-client-sys/0.30.1/source/tracy/common/TracyProtocol.hpp
    title: Vendored client wire 82, inspected locally
  - resource: https://github.com/wolfpld/tracy/blob/c7e1ead8fcb63e440418156ffe310395a7eb2b88/public/common/TracyProtocol.hpp
    title: Installed capture source wire 83, inspected in its local checkout
  - resource: https://github.com/wolfpld/tracy/blob/v0.14.1/public/common/TracyProtocol.hpp
    title: Archived upstream v0.14.1 wire 82
  - resource: https://docs.rs/crate/tracing-subscriber/0.3.23/source/src/reload.rs
    title: Scoped filter reload and callsite cache rebuild, inspected locally
  - resource: file:///home/rektide/src/zxc-decode-tracy/cmake/zxcProfileTracy.cmake
    title: Pinned loopback-only optional native C instrumentation
  - resource: file:///home/rektide/src/subscriber-arrow-ch/design/opamp/live-configuration0.gpt61sx.md
    title: Local precedent for desired versus applied config and exporter generations
  - resource: file:///home/rektide/archive/open-telemetry/opamp-spec/2.4-configuration-management.html
    title: Archived OpAMP remote config, status and effective config semantics
---

# Tracing backends for the PipeWire observer

**Keep graph timing in the Profiler report; use `tracing` to diagnose the observer.** The experimental `app/pw-observe` binds PipeWire's Profiler proxy and writes graph JSONL or Perfetto on stdout. Its `observer.profile_sample` span measures handling a delivered sample in the observer's main loop, including report construction/output. It is not the daemon activation, USB wire time, or an audio presentation timestamp. Keep that division even if both outputs open in timeline viewers.

## Clock and real-time boundary

- For valid stamps from the same activation, scheduling wait is `awake − signal`, busy is `finish − awake`. Keep raw monotonic nanoseconds and graph/connection identity, node ID, cycle/sample counter and async flag. Preserve absent/stale/out-of-order data as unknown, not zero; checked subtraction is necessary but does not prove stamps belong to one turn. A driver clock `nsec`, frame position, rate/quantum and cumulative xruns are different measurements. Use sequence/identity for lineage; do not infer causal order from merged timestamps.
- Rust `Instant` bounds the capture and measures local elapsed time. Tracy zones use its calibrated client timer and are stamped when entered/exited, not with the historical Profiler nanoseconds. Fmt/OTel timestamps are another domain. If a cross-view join earns its cost, record explicit same-host monotonic receipt anchors, connection/run identity and calibration uncertainty; do not subtract `Instant`, Tracy ticks or wall time from PipeWire stamps, nor turn receipt latency into node latency. Keep Perfetto ns→µs conversion in the graph renderer.
- Do not add subscriber calls (including `enabled!`, span drop), C zones, allocation, locks, logging or I/O to PipeWire `process`/SPA data-loop work in this slice. `tracing-tracy` formats fields, uses span extension storage and a thread-local stack, and calls `span_alloc` on enter. A nonblocking file writer only moves file I/O; `fmt` formats on the caller. The listener above is off the daemon's RT thread, but a slow sink can still stall observer dispatch and bias the sample population. If exact native-origin facts later require new instrumentation, first review a preallocated, fixed-record handoff with bounded drain, explicit loss/gaps and an actor-specific origin clock; no subscriber on the producer.

## Tracy: match the capture tool before debugging spans

| Local artifact | Verified contract |
|---|---|
| `tracing-tracy 0.12.0` → `tracy-client 0.19.0` → `tracy-client-sys 0.30.1` | App lock's chain; vendored C++ protocol **82**. Layer and Rust client declare Rust 1.70; isols's edition-2024 toolchain is a separate floor. `registry().with(TracyLayer::default())` (or `TracyLayer::new(Config)`) installs a layer; construction calls `Client::start()`. Events become messages, enter/exit become thread-local zones. |
| `/usr/local/bin/tracy-capture` | Reports **0.15.0 / c7e1ead8**; backing source has wire **83**. The vendored client rejects unequal protocol versions at handshake. Checking only that `tracy-capture` is on PATH is insufficient. |
| Archived Tracy **v0.14.1**, `30997d5c` | Wire **82**. Use pinned collector and viewer from this tag for the Rust lab; verify a live attach and saved artifact before claiming compatibility. Don't patch the protocol integer, silently substitute the installed tool, or assume `.tracy` file compatibility follows from wire compatibility. |

Use the current narrow feature set (`default-features = false`, `enable`, `only-localhost`, `ondemand`, `manual-lifetime`) and inspect the resolved feature tree for unification that re-enables defaults. Without manual lifetime an enabled client can start before `main`; `ondemand` controls capture on connection, not startup or fleet policy. `manual-lifetime` is not a restart API: the Rust client's startup state is process-wide, handles are not shutdown guards, and the low-level shutdown requires no remaining callers. Treat it as process-lifetime for this app; don't call shutdown while global subscribers, spans or workers can still dispatch. `TRACY_PORT` is read at client startup; pass the same port to the collector, and avoid `TRACY_NO_EXIT`/flush-on-exit for an unattended bounded lab. The default config's stack depth is zero; prefer stable zone names (custom `format_fields_in_zone_name = false` via the method if labels grow). For async work use `Instrument` per poll; never keep an enter guard across `.await`. Per-poll zones do not include await time or restore original activation time.

**C Tracy is a separate deployment decision.** `tracy/TracyC.h` exposes `TracyCZoneN`/`TracyCZoneEnd` with a lexical, same-thread pairing; disabled macros compile away without `TRACY_ENABLE`. `~/src/zxc-decode-tracy` has an explicit v0.14.1 source pin and optional static C++ client with on-demand, loopback, no broadcast/sampling/system collection. Reuse the pin/feature discipline, not the probes. Direct C in a patched daemon is not an observer backend and is not RT-qualified by a low-overhead marketing claim. Do not embed independent Tracy clients in one process or assume client streams from separate processes share a clock/track. The installed client/library need not match the Rust bundled one.

## Launch policy, reload and OpAMP

**Launch now:** reusable `TraceArgs` belongs with application policy in `observation/tracing`; binaries flatten it and install once, before work. Maintain `--trace` > `ISOLS_TRACE` > `off`. `RUST_LOG` alone must not activate a sink. If filtering is added, use explicit filter > `RUST_LOG` > sparse app-target default; strictly parse a selected filter (`EnvFilter::builder().with_regex(false).parse(...)`), and apply per layer so the report never depends on trace interest. Fail clearly if a requested backend wasn't built. Leave ordinary USB commands alone. For embedders/tests accept a scoped `Dispatch` instead of imposing a global; thread-local defaults do not follow worker handoffs or future poll/drop automatically. Keep report stdout, diagnostic stderr and any trace artifact distinct.

**Other layers, only when needed:** `tracing-subscriber 0.3.23` `fmt::layer()` gives stderr or `json` structured diagnostics; own any sink guard/flush in the executable. `tracing-chrome 0.7.2` has `ChromeLayerBuilder::build() -> (layer, FlushGuard)` for *observer* timeline files; it does not replace the explicit graph-timestamp renderer. For OTLP, `tracing-opentelemetry 0.34.0` targets OpenTelemetry `0.33` and needs an owned SDK provider/exporter with shutdown, not just a layer. No exporter/async runtime is needed for the current slice. Local `pipewire-native-rs-node` already demonstrates strict launch filtering, explicitly scoped graph/worker dispatch, capped off-native JSON, `pw-verify trace`, and an honest unknown owner-tail receipt. Adopt its boundary, not its whole stack. The first-party `~/src/tracing-durable{,-ch,-otap}` checkouts contain empty README/TS entrypoints, not a usable Rust setup wrapper. `subscriber-arrow-ch` is useful exporter lifecycle design prior art, not a requirement for the observer.

**Reload later:** if a long-lived service needs verbosity changes, use `tracing_subscriber::reload::Layer::new` with a filter and `Handle::reload` on a control thread; it rebuilds callsite interest and cannot recover missed events or backfill existing spans. Test in-flight spans and give each accepted policy a generation. Keep installed sinks, output schema, listen address and Tracy lifetime immutable for now; replace none of them via `SIGHUP`, an environment reread or a filter update. Future exporter replacement needs explicit generations and drain/shutdown of the old owner, not a raw layer swap.

**OpAMP last:** it manages agents; it is not a trace transport. After a local policy owner exists, a separately enabled authenticated client may offer a bounded, allowlisted filter/sampling update through that same validation seam. Local launch policy remains the ceiling. Report `RemoteConfigStatus` against the offered hash and `EffectiveConfig` for what is actually installed; receipt is not application, and rejection retains the last good config. No remote C/RT probes, listener exposure, arbitrary exporter destination or credential reconfiguration in the first contract. Use the local `subscriber-arrow-ch` OpAMP proposal when exporter generations become necessary.

## Lab acceptance and deferrals

Use one private graph with a known active node and a finite capture. Keep a trace-off JSONL/Perfetto witness, then stderr and a pinned wire-82 Tracy run. Have the collector attach at 127.0.0.1 on a dedicated port before useful work (allow for on-demand startup); retain tool commit/flags, attach result, valid saved capture and a visible `observer.profile_sample` zone. Exercise the wire-83 mismatch as a bounded negative case if useful, and reject a missing attach, truncated output or empty capture as proof. Compare matching graph schema/identities, units and plausible per-activation counts, not byte equality across live runs. Check feature-off CLI rejection and no listener in `off`/stderr even in the Tracy-capable build. This is functional evidence, not an RT cost sign-off. Defer C instrumentation, cross-process clock alignment, async writers, backend switching, OTLP and OpAMP until a named unresolved question justifies them. This note used archived/installed source and the capture version banner; it did not run a collection or alter the lab.
