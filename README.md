---
type: ProjectOverview
title: isols — USB periodic link budgets and PipeWire observation
description: Read-only Linux tools for inspecting selected USB commitments and watching audio graph activations over time.
resource: /README.md
status: draft
generated:
  by: model:openai/gpt-6.2-astra
  at: 2026-11-22
sources:
  - resource: "opencode://ses_dde85c69effeEhytWF6f2yb2Il"
    title: Default and configurable ISO and INT display thresholds in the USB tree
  - resource: "opencode://ses_deb3c408bffegbwNM54kKtkdHQ"
    title: PipeWire device formats, ALSA PCM modes, and USB link and controller sharing for bulk devices
  - resource: "opencode://ses_df49096ebffePMRJpFSL1zRxHl"
    title: Native PipeWire graph timeline, combine experiments and selectable tracing backends
  - resource: "opencode://ses_df84e141bffejswl01jphpsuEb"
    title: Kernel-reported USB companion port pairs in the topology tree
  - resource: "opencode://ses_dfaa75c07ffe7KmG3lMezeXSbV"
    title: Native implementation, Linux acquisition, compact directional tree and translator occupancy
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/Documentation/ABI/stable/sysfs-bus-usb
    title: Linux USB sysfs ABI, including active configuration, speed and cached descriptors
  - resource: "opencode://ses_dfaeeaf10ffex5QPRKiT18ipfS"
    title: Host USB topology, active TT modes, FiiO and X-Fi playback settings, and expected CLI behavior
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/drivers/usb/core/hcd.c
    title: usb_calc_bus_time — USB 2 transaction time estimates
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/drivers/usb/common/common.c
    title: usb_decode_interval — service interval units and encoding
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/drivers/usb/core/hub.c
    title: Linux hub configuration — selecting per-port translators or falling back to a shared translator
---

# isols

Which USB link is short on scheduled time, and which devices are asking for it? `isols` traces selected isochronous and interrupt endpoints to the links that carry them. Run it on Linux without opening a USB device or changing its settings.

**To watch audio processing over time**, use the separate [PipeWire observer](app/pw-observe/README.md). It records when combine or loopback nodes were signalled, woke and finished. Open the result in Perfetto or Tracy, with a track per node. No module rebuild or routing change is needed for this view.

For an occasional audible **resync under load**, use the [continuous monitor](app/pw-observe/WATCH.md): see which playback devices reported a correction and mark what you heard against the same journal timeline.

```sh
cargo run --release                             # human topology tree
cargo run --release -- tree --only iso           # trace isochronous endpoints to their root ports
cargo run --release -- tree --only int           # trace interrupt polling, including hub status
cargo run --release -- tree --count              # include selected endpoint counts per direction
cargo run --release -- tree --breakdown          # split modeled vs payload-only time
cargo run --release -- tree --iso-threshold 0.1 --int-threshold 2
cargo run --release -- tree --only bulk          # trace bulk endpoints, including card readers
cargo run --release -- endpoints --only bulk     # address, direction and maximum packet size
cargo run --release -- links                     # rank links by average modeled commitment
cargo run --release -- endpoints --format jsonl  # selected ceilings and active PCM formats
cargo run --release -- share 3-3.4.1 3-3.4.2 3-1  # compare routes before plugging in a flash drive
cargo run --release -- explain 1-3 --if-moved-to 1-1.2
cargo run --release -- watch --interval-ms 500   # changes only, after initial state
```

`isols` is one executable. If its invocation name contains `tree`, `explain`, or `watch`, it selects that subcommand automatically. Only the filename counts, so a directory named `watch` won't change what `./watch/isols` does. For example, after building with `cargo build --release`:

```sh
cd target/release
for view in tree explain watch; do ln -s isols "isols-$view"; done
./isols-tree --format jsonl      # same as ./isols tree --format jsonl
./isols-explain 1-3              # same as ./isols explain 1-3
./isols-watch --interval-ms 500  # same as ./isols watch --interval-ms 500
```

Use paths from **your** tree for `explain`. Link estimates are averages of selected maximum demand. They do not measure actual traffic or establish admission headroom.

### Reading controller ownership in the tree

`usb1  480M  …  [10 root ports on 0000:02:00.0]` means that `1-1` through `1-10` all belong to **one** host controller. The count is the root hub's total, not the number of occupied ports, visible rows, or accessible sockets. A controller can own more than one logical root hub: on the example host, `usb2` is the SuperSpeed side of the same controller as `usb1`.

Two different root ports use separate USB links but can still compete for controller or host bandwidth. Two devices under the same downstream hub also share that hub's uplink. When sysfs exposes the controller's current PCIe link rate and width, the tree prints both (for example, `[reported PCIe link: 8 GT/s ×4]`). Those are kernel-reported link parameters, not a throughput measurement or a map of every shared host bottleneck.

### Reading endpoint types and directions in the tree

Look just below the controller name for `Port pairs (kernel): 1-5 ↔ 2-1`. This means Linux pairs USB 2 path `1-5` with SuperSpeed path `2-1` on that controller. The numbers can differ. The tree uses the port objects’ reciprocal `peer` links in sysfs, including those on external hubs when available. An unlisted port has no observed pairing; to identify a particular case socket, plug a device into it and see which path appears.

The tree lists vacant logical port numbers on each hub and root (`[empty ports: 2,4]`) and shows PCI USB host controllers with `[no root hubs]`. On hub `3-3.4`, empty port 2 means path `3-3.4.2` has no enumerated device. Logical ports don't necessarily map one-to-one to accessible sockets; USB 2 and SuperSpeed ports can share a connector. `isols tree --hide-empty` hides these lists and empty roots/controllers. `--only` shows matching routes without treating filtered devices as vacant. Controller lines use local PCI product names when available, falling back to numeric IDs.

A hub row describes two things: its own translators in brackets, and the link to its parent after `uplink:`. For example, a high-speed hub on `3-3` can forward X-Fi traffic without using any of its own translators when the X-Fi is plugged into a second hub on `3-3.4`:

```text
├─ 3-3  USB 2.0 Hub [MTT]  480M  [TT 0 used / 4 total]  uplink: BULK 1 in / 1 out
│  └─ 3-3.4  USB2.0 Hub  480M  [TT 1 used / 5 total · max 24.88% port 1]  uplink: BULK 1 in / 1 out
│     ├─ 3-3.4.1  SB X-Fi Surround 5.1 Pro  12M  [TT port 1]  ISO 1.09% in / 23.68% out
```

`TT used / total` counts independent translators serving attached slow devices, not occupied sockets. `max` is the busiest translator's **average** slow-side periodic time, including devices that share it. The badge describes the full topology even when `--only` filters the demand columns. Known-zero directions are omitted; `?` indicates unknown demand. Percentages combine modeled transaction time and any payload-only lower bounds; `--breakdown` shows the two parts separately. With `--count`, `INT 8.68% 5 in` means five selected interrupt IN endpoints together account for 8.68% on that link. BULK values are always counts.

The human tree hides ISO and INT directions below **1% of link time** by default. Set `--iso-threshold PCT` and `--int-threshold PCT` independently; for example, `--int-threshold 0.1` shows the X-Fi's 0.12% INT demand. Use `0` to show every nonzero value. The cutoff uses the combined, unrounded value for each direction even with `--breakdown`. Unknown demand, BULK counts, TT badges, topology, and JSONL output are unaffected.

`ISO` is **isochronous** demand, such as the audio packets on a USB DAC. `INT` is **interrupt** demand, such as a receiver's recurring mouse polls. Both compete for periodic time. In one snapshot the Keychron's five interrupt endpoints accounted for about **8.68% INT** on its own link, with no ISO endpoints. For the X-Fi, the same calculation gave **24.76% ISO** (audio and feedback) and **0.12% INT**. A **modeled** percentage estimates transaction time including overhead; a **payload-only lower bound** counts just the bytes at the link's speed. The TT slow-side figure describes the slow transactions serviced by that translator; the hub uplink has its own accounting.

**All three types are directional.** `IN` means device → host; `OUT` means host → device. Mouse motion is typically interrupt IN, DAC playback is ISO OUT, and the DAC's feedback can be ISO IN. A card reader can have one bulk endpoint in each direction. For ISO and INT the tree shows demand; for bulk it counts selected endpoints. Each `--only` filter (`iso`, `int`, or `bulk`) keeps matching endpoints and their ancestor ports. A hub in the bulk tree may simply carry a child's bulk traffic.

**What about storage?** A bulk-only card reader has no periodic demand even during a large file copy. The host schedules its bulk IN and OUT transfers using available capacity; they have no recurring reservation. USB interrupt and isochronous transfers are host-scheduled too. Endpoint types belong to the selected interface setting: changing throughput does not change those types, although selecting a different setting or re-enumerating as another device can change the endpoint set.

For bulk, `isols links` answers a per-packet question: **how long would just the payload of one full packet take on this link?** On a 480 Mb/s link, a 512-byte packet gives `512 × 8 / 480 ≈ 8.53 µs`. This lower bound excludes protocol overhead, link encoding, retries, and waiting. The descriptor says nothing about how often packets are sent. In link JSONL, `bulk_endpoints[].payload_us_per_max_packet` has units of µs per full packet; periodic totals have units of µs per **millisecond**. Do not add the two.

Consider a USB audio output at `1-3`: its selected full-speed endpoint asks for up to **582 bytes every 1 ms**. Sending those bytes at 12 Mb/s takes 388 µs before overhead. Linux’s USB 2 timing model estimates **461 µs per 1,000 µs frame**, or **46% of that link’s time**, for the OUT transaction at maximum payload. Playing silence needn’t release any of that commitment. And the Bluetooth dongle at `1-1.4` contributes nothing to *that link*: its path goes through root port 1, not root port 3.

### Which port should I use for a flash drive?

Start with `isols tree`. To avoid a shared hub uplink, look for another root port or controller; to avoid sharing a USB controller, look under a different `Controller` heading. For a specific comparison, `isols share` accepts occupied and vacant logical ports without plugging the flash drive in.

```sh
isols share 3-3.4.1 3-3.4.2 3-1 4-2 2-2
```

On the example host, `3-3.4.2` shares the `3-3` and `3-3.4` hub uplinks with the X-Fi at `3-3.4.1`. `3-1` and `4-2` don't share a USB link with it but are on the same controller. `2-2` is on a different controller. For a USB 3 stick, prefer a separate SuperSpeed route if you want both speed and less contention. Check the reported connector peer: the USB 2 and SuperSpeed sides of one socket aren't two places to plug in devices. If the peer is occupied, don't assume the socket is free just because the logical port is vacant. Note which path the stick actually takes after plugging it in.

The observed link-rate ceiling is the slowest known rate on that route, including the root hub's advertised rate. It is not a throughput forecast or a negotiated speed for a vacant port. “No shared USB link” does not rule out shared controller or upstream host resources. Use `--format jsonl` for a `port_sharing` record per comparison.

### Read the current USB audio mode

The human tree adds a device badge such as `[PCM 44.1kHz/24b out]` for configured USB audio streams. `out` is playback and `in` is capture; different modes are listed separately. `24b` is the nominal integer PCM depth even if the samples occupy a 32-bit container; `32f` means 32-bit float, and `?b` means the format doesn't give a known PCM depth. The badge doesn't imply that audio is playing: a sound server can hold the device configured while idle. Use `--no-audio` to hide the badges or `isols endpoints` for full PCM details.

[`isols-alsa`](audio/linux/src/lib.rs) reads `rate` and `format` from `/proc/asound/cardN/pcmD{p,c}/subK/hw_params`. It finds the USB port by matching `cardN/usbbus` against the `busnum` and `devnum` attributes under `/sys/bus/usb/devices`. The badge describes the ALSA hardware stream, not the converter's effective precision or the PipeWire graph rate. Closed or unconfigured substreams don't get a badge.

## What repeats, and how often?

Isochronous means the endpoint gets a recurring service opportunity. **1 ms is common for full-speed audio, not universal.** Decode the endpoint’s `bInterval` at its negotiated speed:

| Endpoint speed | ISO service interval | Examples |
| --- | --- | --- |
| Low speed | Isochronous transfers are unsupported | Interrupt input is possible |
| Full speed | `2^(bInterval − 1)` × 1 ms | `1` → 1 ms; `2` → 2 ms |
| High speed or SuperSpeed | `2^(bInterval − 1)` × 125 µs | `1` → 125 µs; `4` → 1 ms |

Use only the selected configuration and interface alternate setting. A headset can advertise several audio modes while selecting one with zero ISO payload. Include feedback endpoints. Decode high-speed transactions per microframe from `wMaxPacketSize`; for SuperSpeed use the companion descriptor’s bytes per interval (and the extended companion where applicable). Counting only the base packet size can understate a commitment.

## Which percentage, on which connection?

Walk from endpoint to root port. On **each shared link**, sum the time attributable to endpoints whose traffic traverses it. Keep controller, root port, hub port chain, and negotiated speed visible. A hub’s downstream links and upstream link are different places to inspect the same traffic; adding their percentages together double-counts it. USB 2 and SuperSpeed paths on the same connector also have separate budgets.

Every percentage should name its denominator. In the example, 461 µs is **46% of a frame**, but about **51% of the 900 µs full-speed periodic allowance**. On high-speed USB 2 the periodic limit is normally 100 µs per 125 µs microframe. Interrupt endpoints compete for that allowance too: show ISO and interrupt subtotals side by side. Bulk traffic can fill idle time without making a periodic reservation.

For endpoints with different intervals, report the average as the sum of each transaction’s modeled time divided by its own interval. Report the busiest frame or microframe separately when placement is known. Two endpoints served every other frame might land in the same frame or alternate; their averages are identical. If the controller doesn’t expose placement, label peak and admission headroom **unknown**. Likewise, where a split or SuperSpeed timing model is unavailable, show the payload commitment and leave the time estimate unknown. A descriptor is evidence of demand, not a measurement of wire occupancy.

## Would moving my DAC to the hub help?

In the example snapshot the FiiO is directly on `1-3`. Suppose you move it to vacant port 2 of the 480 Mb/s hub at `1-1`, next to the Bluetooth adapter on port 4. A **transaction translator (TT)** buffers data so the host can use the fast uplink while the slower downstream transaction takes place. The DAC still runs at 12 Mb/s. Here is how to read that **hypothetical move**, isolating the DAC’s contribution:

```text
isols explain 1-3 --if-moved-to 1-1.2
  endpoint       FiiO playback OUT          up to 582 B every 1 ms (same setting)
  downstream     1-1.2 at 12 Mb/s           est. 461 µs / 1 ms frame (46%)
  translator     hub 1-1, TT for port 2     independent of Bluetooth on port 4
  uplink         1-1 at 480 Mb/s            shared with Bluetooth
                 payload alone: 9.7 µs / 1 ms (0.97%); split reservation: unknown
```

The **9.7 µs** is `582 × 8 / 480` at maximum payload. It is a lower bound for carrying that packet, not the time the scheduler must reserve: the host issues split transactions in 125 µs microframes, with protocol overhead and placement constraints. Both single- and multi-TT hubs get the faster upstream transfer. What multi-TT buys is **concurrent slow transfers on different ports**.

The port comparison must follow these rules:

| Topology | What the report should say |
| --- | --- |
| Direct root port | No external TT on this path; no hub uplink to charge. |
| Single-TT hub, two full-speed devices | Both draw on one translator’s schedule. Swapping ports on this hub does not separate them. |
| Active multi-TT hub, devices on separate ports | Show a translator per port and one shared uplink. Playback and capture on the **same device** still share its downstream link and translator. |
| Full-speed hub plugged into one multi-TT port | Its children still share that port’s translator. Trace the path to the actual high-speed/full-speed boundary. |

Use the hub’s **active mode**, not its product name or its best advertised capability. For example, on this host `/sys/bus/usb/devices/1-1:1.0/bInterfaceProtocol` read `02` (active multi-TT). Linux can fall back to single-TT even on a multi-TT-capable hub. If mode cannot be established, report it as unknown rather than predicting isolation.

## Why do two DACs playing the same audio cost different amounts?

In the example snapshot, both the FiiO and the Creative X-Fi played **48 kHz × 2 channels × 3 bytes = 288 bytes/ms** of nominal PCM. An endpoint comparison should explain the difference without requiring a USB capture:

| Selected 24-bit playback setting | Nominal PCM | USB ceiling per 1 ms | What changes at 96 kHz? |
| --- | ---: | ---: | --- |
| FiiO E10 / WEILIANG | 288 B | 582 B OUT | Same setting and ceiling; this setting covers both rates. |
| X-Fi Surround 5.1 Pro | 288 B | 294 B OUT + 3 B IN feedback | A different setting raises the OUT ceiling to 582 B. |

This gives `watch` a concrete test: switching the FiiO from 48 to 96 kHz at 24-bit stereo should change nominal PCM while leaving the USB commitment unchanged. Making the same switch on the X-Fi should change both. Selecting the FiiO’s 16-bit stereo setting instead should lower its OUT ceiling to 388 B/ms. Label nominal PCM as calculated from the active hardware format, not as measured bus traffic.

## Views

| Command | Question it answers |
| --- | --- |
| `isols links` | Which endpoints cross each link? Links are ranked by periodic demand; bulk entries show a payload-only bound per full packet. |
| `isols tree` | Which controllers, root hubs, ports, and translators carry the traffic? |
| `isols share REFERENCE PORT...` | Which candidate ports share USB links or a controller with the reference? |
| `isols explain PATH --if-moved-to PORT` | For the same endpoint setting, which links and translators would gain or lose that demand? Label predictions and unknowns. |
| `isols endpoints` | Which interface, alternate setting, endpoint address, and direction account for each periodic commitment or bulk maximum packet size? |
| `isols watch` | What changed when a stream started, a headset switched modes, or a device disappeared? |

### Linux acquisition and library use

`/sys/bus/usb/devices` is a kernel-provided index of USB device and interface symlinks. The [USB sysfs ABI](https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/Documentation/ABI/stable/sysfs-bus-usb) documents active configuration, cached descriptors and negotiated speed; libusb itself is a listed consumer. The active interface and `ep_*` attributes are Linux-specific. This is a good interface for a read-only Linux inspector: udev would help *notify* on hotplug, but enumeration alone doesn't tell us the selected endpoint commitments. No `lsusb` subprocess, libusb claim, udev daemon or usbmon permission is required. A scan spans multiple file reads; hotplug or a setting change can yield an incomplete snapshot.

| Package | Reusable entry point |
| --- | --- |
| [`isols-usb`](usb/model/src/lib.rs) | `Snapshot`, `Device`, `Endpoint`: ordinary Rust values with Serde support |
| [`isols-linux`](usb/linux/src/lib.rs) | `scan(&Path)` reads a USB bus directory, including one supplied as a fixture |
| [`isols-budget`](usb/budget/src/lib.rs) | `links(&Snapshot)` and `moved(&Snapshot, from, to)` calculate routes without performing I/O |
| [`isols-alsa`](audio/linux/src/lib.rs) | `streams(proc_asound, sys_usb_devices)` joins selected USB PCM streams to USB paths |
| [`isols`](app/cli/src/main.rs) | Human reports, JSON Lines, polling and shell completions |

For example, a Rust consumer with path dependencies on `usb/linux` and `usb/budget` can compare placements in memory:

```rust
let current = isols_linux::scan(std::path::Path::new("/sys/bus/usb/devices"))?;
let prediction = isols_budget::moved(&current, "1-3", "1-1.2")?;
for link in isols_budget::links(&prediction) {
    println!("{}", link.path);
}
```

`--format jsonl` emits one JSON object per line: `schema` (currently `1`), `type`, and `data`. The default JSONL view is ranked links; `tree --format jsonl` emits controller, root-hub and port records. `explain` adds `scenario`; `watch` adds a one-based `sample` index and reports before/after values on changes. Warnings are records too. A link's `estimated_us_per_ms` is `null` unless all its periodic demand is modeled. ISO/interrupt subtotals and each contributor's `basis` distinguish modeled time, payload-only bounds, and unaccounted demand. For bulk endpoints, `packet_bytes` is the descriptor's maximum packet size and `interval_us` is `null`. For example:

```sh
isols endpoints --format jsonl | jq -c 'select(.type == "endpoint") | .data | {path, kind, direction, bytes, interval_us, packet_bytes}'
```

Tune polling with `watch --interval-ms N`; `--count N` bounds the number of scans. `--no-audio` skips procfs enrichment; `--sysfs DIR` and `--asound DIR` select other roots. `watch` can miss short-lived states between polls. This version does not sample traffic via usbmon or inspect rejected settings or controller placement.

### Terminal rendering

The default tree, ranked reports and JSONL are native Rust and work in a pipe. The optional [`app/tty`](app/tty/Cargo.toml) program uses the same scanner and budget library with the renderer from the sibling `../bombshurs/tty` checkout. Build it explicitly:

```sh
cargo run --release --manifest-path app/tty/Cargo.toml -- --help
```

Bombshurs at `95cc3637b116` builds bundled C11 code from its Rust `tty/build.rs`. It runs natively, without Wasm or JavaScript. Its layout engine supports cell diffs; this consumer uses bounded line-mode frames and `--watch` skips unchanged frames. A one-shot topology tree needs neither. The separate manifest lets you edit and measure the local renderer while keeping the main workspace buildable on its own.

## When Linux says no

A sound card can enumerate successfully and still be refused when its driver selects a streaming alternate setting. Watch `journalctl -kf` while making the change. A bandwidth refusal (`-ENOSPC`, often logged as “Not enough bandwidth”) at that transition is stronger evidence than a utilization estimate. A rejected setting may never appear in the active snapshot; keep the attempted mode separate from what was admitted. Even a modest average can hide a microframe that cannot fit the new transfer.

A whole hub disconnecting with protocol errors (`-71`) is different evidence: inspect its upstream cable, connector, and power first. Neither symptom can be diagnosed from the `480M` in `lsusb -t`; that number is negotiated speed.
