---
type: UsageGuide
title: Catch an audible change in a running combine graph
description: Correlate heard marks, ALSA follower corrections, combine buffer resizing and native PipeWire profiler incidents without rerouting audio.
resource: /app/pw-observe/WATCH.md
status: experimental
generated: { by: "model:openai/gpt-6.2-astra", at: 2026-11-24 }
sources:
  - { resource: "opencode://ses_df49096ebffePMRJpFSL1zRxHl", title: "Observed desktop follower resyncs, checked their source paths and implemented journal correlation" }
  - { resource: "opencode://ses_df34a9d70ffeDWIEb20QM7yCAU", title: "Native profiler watch implementation and detector checks" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/spa/plugins/alsa/alsa-pcm.c#L3186-L3240, title: "Playback follower resync, rate limiting, rewind/silence requests and DLL reset" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/modules/module-combine-stream.c#L533-L604, title: "Combine compares stream delays and resizes per-stream delay buffers" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/pipewire/settings.c#L144-L147, title: "Daemon log-level metadata accepts the topic configuration string at runtime" }
  - { resource: https://github.com/PipeWire/pipewire/blob/1.6.9/src/modules/module-profiler.c#L326, title: "Oversized driver samples are skipped before emission" }
---

# Catch the next glitch

PipeWire on this desktop already reports **actual ALSA playback follower resyncs**. Start with that journal; it includes history from before you launched the tool. Add the graph watcher to see whether a resync coincides with an xrun, a late node, or a new graph quantum. Mark what you hear, so that a correction during apparently normal playback is distinguishable from one associated with a sound.

```sh
cd ~/src/isols
w=app/pw-observe/bin/combine-watch
"$w" devices               # e.g. front:0 → a particular alsa_output node, now
"$w" resyncs '1 hour ago'   # per-device counts from existing PipeWire logs; no build needed
"$w" corrections '5 min ago' # individual timestamped messages and requested sizes
"$w" bursts '1 hour ago'    # cases where multiple playback devices reported within 20 ms
"$w" start                 # build, then start the external profiler in a user service
"$w" follow                # Ctrl-C closes the viewer; the service keeps observing
```

When you hear it, use a second terminal (or bind the absolute `mark` command to a key):

```sh
~/src/isols/app/pw-observe/bin/combine-watch mark 'right speaker slipped during build'
~/src/isols/app/pw-observe/bin/combine-watch show
```

`show` displays entries from **60 seconds before to 10 seconds after the latest mark this boot**. Run it again after 10 seconds to include the complete following context. Change the two sides independently, in seconds: `"$w" show --before 180 --after 30`. To inspect a recent window without a mark, use `"$w" show --now --before 180`; the same 10-second after default applies, though future entries aren't available yet. Both modes show PipeWire daemon messages, observer records and heard marks from the current boot.

The marker includes the host's one-minute load average and CPU `some avg10` pressure (percent of time with runnable tasks waiting for CPU over the last 10 seconds). These are system-level context, not a measure of audio-thread load. The native profiler supplies the graph timing. A retrospective mark includes human reaction time; use it to compare a cluster of events, not to identify a single audio sample.

`start` uses a transient user unit, `isols-combine-watch.service`, on the default desktop graph. It retries on observer/daemon failure and survives closing the terminal; run `start` again after login if the user manager has stopped. `status` and `stop` operate only on this unit. PipeWire, the observer and marks share the user journal's retention policy. No tracing collector, C module installation, or live audio configuration change is needed. `devices`, `resyncs`, `mark`, `show` and `follow` can also be used **without** the profiler or the sibling Rust checkout. If you want essentially no extra collection cost, just use `mark` and `show` with the existing journal.

## Which component readjusted?

**1. ALSA playback: direct evidence.** One actual line from November 24, 03:37:29 local:

```text
spa.alsa: front:4p: follower avail:240 delay:240 target:512 thr:256, resync (5 suppressed)
```

In PipeWire 1.6.9 this comes from `alsa_write_sync`: with `delay < target` the code requests `target − delay` frames of silence; with `delay > target` it requests a rewind of the difference. Here that was 272 frames (about 5.7 ms at 48 kHz). In the same ~11 ms window the Dell, X-Fi and FiiO playback PCMs also logged shortfalls. The four path-to-device associations matched the live registry after the event. Card numbers can change across re-enumeration. The logged frames are correction **requests**, not measured silence at the speakers. The message is rate-limited; `reported_suppressed` in the roll-up is the sum of reported limiter values, **not** a count of additional proven audible glitches. The roll-up ignores capture-side resyncs, which have different semantics.

`bursts` scans that same journal without attaching a client to PipeWire. Each JSON line flags a new warning with **another distinct playback device in the preceding 20 ms**. It uses monotonic journal receipt times from one boot. `error_frames = delay − target`; a negative value means the silence path. Four warnings can produce three successively larger groups. These are candidates to listen for, not four independent clocks proven to have slipped simultaneously.

**2. Combine-stream delay compensation: different direct evidence.** The installed `pw-combine.conf` enables `combine.latency-compensate`. When a stream delay changes, the C module can take the largest stream delay, subtract each stream's delay, and adjust that stream's delay buffer. The Info line `stream N latency compensation samples:M` is logged when buffer size needs to change; it gives the requested new size, not the delta or confirmation that allocation succeeded. For rule-matched streams, `N` is the target's registry ID (third column of `devices`, valid during that object's lifetime). At the observed default daemon log level `2` (Warn) you won't see these Info messages. If you specifically want them, PipeWire **1.6.9**, with combine loaded in the daemon, supports this temporary change:

```sh
pw-metadata -n settings 0 log.level                 # note original setting before changing it
# Example ONLY when original is '2' with no topic overrides:
pw-metadata -n settings 0 log.level '2,mod.combine-stream:3'
# ... mark/listen and inspect the journal with combine-watch ...
pw-metadata -n settings 0 log.level '2'             # restore your original string
```

This affects daemon logging until restored or the daemon restarts. The helper does not set it. For an external module host, the host owns that topic. The [instrumented C lab](../../audio/combine-lab/README.md) can demonstrate successful target queues without modifying desktop audio; those probes alone don't establish a resize.

**3. Graph scheduling: circumstantial evidence.** A profiler xrun delta, long wait or busy interval, or quantum change near the mark can help distinguish a late graph from a correction limited to one follower. These measurements describe the graph activation; they cannot confirm a combine resize, speaker-to-speaker phase, or the sound that reached the room. Counter baselines and health records are useful even when no incident occurs. The [short timeline capture](README.md) remains available for zooming in on individual nodes.

The watch subscribes once and aggregates matching graphs into one-second incident windows. A new wait or process interval at least half the driver quantum, an increasing xrun count, or a graph rate/quantum change can trigger a record. Records include selected node and ALSA-node context and reported follower clocks. Repeated activations and initial counter values aren't xrun spikes. Detail is capped; `omitted` counts omitted observations. Linux pressure/load readings are taken at flush time. Every 30 seconds the heartbeat reports how many samples actually included the selected graph.

**Check `coverage` before interpreting quiet periods.** On this host a 30-second interval received 11,251 samples but **zero** from the combine graph, despite `pw-dump` marking it running. The PCI-input driver group then included 144 running followers, 131 named `PulseAudio Volume Control`; `pw-top` also lacked timing for that group. PipeWire 1.6.9 builds a whole driver record in a fixed 16 KiB buffer and skips oversized records. That is a plausible cause here. `no_matching_graph_samples` means timing was unavailable, not glitch-free playback. The journal-based resync/mark monitor still works. For a comparison you can close an unused volume-meter UI and inspect the next heartbeat without changing audio routing.

For a useful comparison, mark the sound in both a busy and an ordinary session; also note an interval with similar resync warnings where playback **sounded fine**. A repeated association to one device or to a multi-device cluster is more informative than the raw number of warnings. If the sound is a sustained stereo-image shift rather than a tick or brief dropout, the next measurement would be relative output delay over time.
