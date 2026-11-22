---
type: ProjectOverview
title: isols — USB periodic link budgets
description: A proposed Rust CLI for tracing USB isochronous commitments to the links that carry them.
resource: /README.md
status: draft
generated:
  by: model:openai/gpt-6.2-astra
  at: 2026-11-22
sources:
  - resource: "opencode://ses_dfaeeaf10ffex5QPRKiT18ipfS"
    title: Host USB topology, active endpoint snapshot, and project design
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/drivers/usb/core/hcd.c
    title: usb_calc_bus_time — USB 2 transaction time estimates
  - resource: https://github.com/torvalds/linux/blob/4843f6873f7c4835e62f2c73ba0fd538e57a2f22/drivers/usb/common/common.c
    title: usb_decode_interval — service interval units and encoding
---

# isols

Which USB link is short on scheduled time, and which devices are asking for it? `isols` is a planned read-only Linux CLI in Rust. Its default view will show **estimated committed time per link**, with the endpoints that contribute to it. This README describes the proposed tool.

Consider a USB audio output at `1-3`: its selected full-speed endpoint asks for up to **582 bytes every 1 ms**. Sending those bytes at 12 Mb/s takes 388 µs before overhead. Linux’s USB 2 timing model estimates **461 µs per 1,000 µs frame**, or **46% of that link’s time**, for the OUT transaction at maximum payload. Playing silence needn’t release any of that commitment. And the Bluetooth dongle at `1-1.4` contributes nothing to *that link*: its path goes through root port 1, not root port 3.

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

A full-speed sound card behind a high-speed hub is the important mixed-speed case. It needs a full-speed transaction downstream **and** split transactions in specific high-speed microframes upstream. The hub’s transaction translator (TT) connects those schedules: a single-TT hub shares a translator across its slower devices; a multi-TT hub can isolate them by port. Moving a device between sockets on the same hub may therefore help, or may leave the constraint unchanged. Show the translator and both sides; don’t copy the downstream percentage onto the faster link.

Every percentage should name its denominator. In the example, 461 µs is **46% of a frame**, but about **51% of the 900 µs full-speed periodic allowance**. On high-speed USB 2 the periodic limit is normally 100 µs per 125 µs microframe. Interrupt endpoints compete for that allowance too: show ISO and interrupt subtotals side by side. Bulk traffic can fill idle time without making a periodic reservation.

For endpoints with different intervals, report the average as the sum of each transaction’s modeled time divided by its own interval. Report the busiest frame or microframe separately when placement is known. Two endpoints served every other frame might land in the same frame or alternate; their averages are identical. If the controller doesn’t expose placement, label peak and admission headroom **unknown**. Likewise, where a split or SuperSpeed timing model is unavailable, show the payload commitment and leave the time estimate unknown. A descriptor is evidence of demand, not a measurement of wire occupancy.

## Proposed views

| Command | Question it answers |
| --- | --- |
| `isols` | Which links carry the most periodic time? Show µs, interval, and % of link time; identify the model used. |
| `isols tree` | Which ports share an upstream link or translator? Where would moving a device change its path? |
| `isols endpoints` | Which interface, alternate setting, endpoint address, and direction account for the bytes per interval? |
| `isols watch` | What changed when a stream started, a headset switched modes, or a device disappeared? |

Start with Linux sysfs topology, negotiated speeds, active `ep_*` entries and binary USB descriptors. Keep **advertised modes**, **selected commitments**, and **observed traffic** distinct. Optional traffic sampling via `usbmon` can report completed payload bytes over a stated window; it cannot measure exact time on the wire. An unavailable controller counter must not turn into a displayed `0%`.

## When Linux says no

A sound card can enumerate successfully and still be refused when its driver selects a streaming alternate setting. Watch `journalctl -kf` while making the change. A bandwidth refusal (`-ENOSPC`, often logged as “Not enough bandwidth”) at that transition is stronger evidence than a utilization estimate. A rejected setting may never appear in the active snapshot; keep the attempted mode separate from what was admitted. Even a modest average can hide a microframe that cannot fit the new transfer.

A whole hub disconnecting with protocol errors (`-71`) is different evidence: inspect its upstream cable, connector, and power first. Neither symptom can be diagnosed from the `480M` in `lsusb -t`; that number is negotiated speed.
