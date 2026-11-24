---
type: Experiment
title: Private PipeWire combine-stream C witness
description: Source-pinned instrumented sink-mode combine-stream in a separate client against a disposable PipeWire daemon.
resource: /audio/combine-lab/README.md
status: draft
generated:
  by: model:openai/gpt-6.1-terra
  at: 2026-11-24
sources:
  - resource: "opencode://ses_df4902fefffeew6yx2luQp6zj1"
    title: Private client implementation, instrumented queue witness, and capture verification
  - resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/modules/module-combine-stream.c
    title: PipeWire 1.6.9 combine-stream source, pinned by SHA256 below
  - resource: https://github.com/wolfpld/tracy/tree/c7e1ead8fcb63e440418156ffe310395a7eb2b88
    title: Tracy client and capture 0.15.0, protocol version 83
---

# Combine-stream internal C witness

This small isolated experiment instruments the actual PipeWire **sink-mode**
combine-stream implementation. It does not change the user's daemon, install a
module, implement DSP, or measure production behavior. The standalone
`pipewire` client loads our uniquely named module and connects to a separate
private daemon. Two null sinks, an explicit dummy clock, manually linked DSP
ports, and a silent `pw-cat` source make the callback run without a session
manager or audio hardware.

## Run

From the repository root:

```sh
audio/combine-lab/test/run
```

Requires PipeWire **1.6.9** runtime, development and SPA headers/modules,
`gcc`, `g++`, `pkg-config`, `patch`, `curl` (only if the source is absent),
`pw-link`, `pw-cat`, `timeout`, `flock`, `sha256sum`, `nm`, Bash, and Tracy 0.15.0 `tracy-capture` and
`tracy-csvexport` on PATH. The build uses
`/usr/local/src/tracy-git/repo/public/TracyClient.cpp` and headers. Source is
fetched, if absent, into `.test-agent/combine/module-combine-stream.c`; its
SHA256 must be `9b0c876f14037516bff61463dca2ef19a62759bc628a70f1fdda00352509463d`.
The [patch](combine-lab.patch) omits private `config.h`, uses version 1.6.9,
and adds Tracy zones; patched source SHA256 is
`3b1c52cfa042a75465fde99be3da3ac6a010899b6d5dd9885784ba20fddf8fae`.
The build uses public PipeWire headers and writes only ignored
`.test-agent/combine/` scratch. Its shared module exports the normal
`pipewire__module_init` entrypoint under the filename
`libpipewire-combine-lab.so`.

The smoke creates a fresh private runtime and configuration directory, sets
both `XDG_RUNTIME_DIR` and `PIPEWIRE_RUNTIME_DIR`, pins `PIPEWIRE_REMOTE` to
its absolute private socket, and disables D-Bus fallback. It starts its own
server and a **persistent, separate** module-hosting client, not a one-shot
`pw-cli load-module`. It links both target streams and the source explicitly.
It bounds startup and capture and terminates its subprocesses on exit. The
embedded Tracy client is on-demand, localhost-only on port 8186, with broadcast,
sampling, system tracing and callstacks compiled out. The script refuses to
start if that port is already accepting connections; don't run concurrently.
The private daemon grants same-user clients unrestricted access in legacy mode:
this is appropriate only for this isolated experiment.

## Captured evidence

The completed local run wrote
`.test-agent/combine/evidence/combine-lab.tracy` and
`.test-agent/combine/evidence/zones-events.csv`; these are ignored scratch,
overwritten on a later run. The trace SHA256 at the recorded run was
`4478aad62a5325af6601ed7a23cc657d52683a5308d1c7ad2ac45f6240f126f8`.
Tracy capture and CSV export were 0.15.0, commit `c7e1ead8`, whose
`TracyProtocol.hpp` declares wire protocol **83**. The capture reported 707
zones over 8.08 seconds. Export contained 141 `combine-lab.combine_process`
zones and 282 `combine-lab.target_queue_ok` zones. The latter is emitted only
when `pw_stream_queue_buffer(s->stream, out)` returns zero, inside the
sink-mode per-target loop. Target-state zones reported both streams streaming.
The script checks that both kinds of zone exist; the counts above are a single
observation, not a latency benchmark or proof of physical audio output. It
does not claim full lifecycle coverage: module initialization and target
creation can precede the on-demand capture connection.
