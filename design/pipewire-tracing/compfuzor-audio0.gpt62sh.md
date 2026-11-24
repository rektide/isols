---
type: Investigation
title: Compfuzor audio graphs for isols
description: The live stereo fan-out and separate dictation stream, the staged 5.1 router, and a read-only first tracing exercise.
resource: /design/pipewire-tracing/compfuzor-audio0.gpt62sh.md
status: draft
generated: {by: 'model:openai/gpt-6.2-sol#high', at: 2026-11-24}
sources:
  - resource: "opencode://ses_df4902fedffezt01x3b634oEQc"
    title: Compare Compfuzor playbooks, installed user units, and workhorse's live PipeWire links
  - resource: "opencode://ses_df4902fefffeew6yx2luQp6zj1"
    title: F scout on the 5.1 playbooks, standalone port, and common GitHub and Tangled lineage
  - resource: https://github.com/rektide/compfuzor/blob/1641e1a9d769811509d066a669d64f24711b8d2e/pw-combine.etc.pb
    title: Stereo combine-stream rule and user installer
  - resource: https://github.com/rektide/compfuzor/blob/1641e1a9d769811509d066a669d64f24711b8d2e/pw-surround.etc.pb
    title: Vendored surround scripts and site-specific routing defaults
  - resource: https://github.com/rektide/pw-surrounded/tree/159632b1cf1b581e995c7b7fd1164e4a1e14239d
    title: Standalone TypeScript surround scripts and planned CLI
---

# Compfuzor audio graphs for isols

**Start with the running `combine_sink` graph.** It already exercises virtual routing, a capture-led driver group, and several USB playback endpoints. Hex is a separate microphone client. The staged surround setup is a good follow-on for per-channel tracing, not a prerequisite for the first capture.

## What workhorse was running

In a read-only PipeWire 1.6.9 snapshot on 2026-11-24, `pactl info` named `combine_sink` as the default playback sink. `pw-dump` showed active FL/FR links from the PCI analog input to the `pw-loopback` capture stream, and from the loopback playback stream to `combine_sink`. The module's five `output.combine_sink_*` streams each had two passive links to a stereo hardware sink: BS5P-ARC, WEILIANG/FiiO E10, Dell AC511, Creative X-Fi, and the PCI IEC958 output. All five, the loopback pair, and `combine_sink` reported the PCI analog **input** (`alsa_input.pci-0000_0b_00.4.analog-stereo`) as their graph driver. The module's internal fan-out is not a collection of public PipeWire `Link` objects between the virtual sink and the fan streams; the visible links go from those streams to their hardware targets.

`hex` had an active `capture_MONO → input_MONO` link from the USB RØDE NT1 in a different driver group. Its service also had a `pw-dump --monitor --no-colors` child. Neither fact makes it the playback router: [Compfuzor's Hex playbook](file:///home/rektide/src/compfuzor/hex.src.pb) deploys `anomalyco/hex` voice dictation. Also, `filter-chain.service` was running the distro's generic `pipewire -c filter-chain.conf`; neither the unit name nor a staged playbook establishes active `surround_51_*` or EQ nodes. Neither was present in the snapshot. `pavucontrol` had 51 monitor links; those are relevant load, not additional playback branches. `RUNNING` and active links are not evidence of audibility.

## Offerings and deployment boundaries

Paths in this table are in `~/src/compfuzor` unless noted. Per [AGENTS.md](file:///home/rektide/src/compfuzor/AGENTS.md), playbooks use the local Ansible connector (`ansible-playbook -i 'localhost,' -c local …`); keep host overrides in private YAML. These offerings use `tasks/compfuzor.includes` and its `fs_*`, `gen_bins`, and/or `systemd` tasks. Rendering, installing into a user config, and activating a graph are separate actions. No playbook or activation script was run for this note.

| Offering | Source and caveat |
| --- | --- |
| Stereo fan-out | `pw-combine.etc.pb:8–57` stages `/etc/opt/pw-combine-main/pw-combine.conf`; the user's active drop-in symlinks it. `libpipewire-module-combine-stream` duplicates FL/FR to a positive `alsa_output.*`/`eq_sink*` allowlist with latency compensation. The allowlist replaced an observed negated-match failure; Bluetooth and other virtual sinks are omitted. The installer uses `XDG_CONFIG_DIR` rather than `XDG_CONFIG_HOME`. `pw-ulimit.etc.pb:7–23` stages the installed `LimitNOFILE=65536` drop-in as headroom for a reported combine-stream FD leak, not a fix for the leak. |
| Permanent line-in | `pw-loopback.srv.pb:5–40` declares a source and no `-P` destination; WirePlumber selected `combine_sink` in the observed graph. The installed unit is older: `~/.config/systemd/user/pw-loopback.service` resolves through `/srv/pw-loopback-main/etc` to `/etc/opt/pw-loopback-main/pw-loopback.service`, with a local `BindsTo`/`After` drop-in. Use `systemctl --user cat pw-loopback.service`, not the playbook alone, to identify its effective dependencies. A stalled capture driver can stall the entire playback group. |
| EQ scenarios | `pw-eq.etc.pb`, `files/pw-eq/pw-eq-gen.js:135–195`, and the `pw-eq-{fiio,global}.etc.pb` units plus their wrappers in `files/pw-eq-{fiio,global}/`. Branch: `combine_sink → eq_sink → FiiO`; the direct FiiO branch still exists and needs separate gain handling to avoid duplicate feed. Global: `eq_global → combine_sink → hardware`; the different name avoids self-feedback. Use the generator with explicit node/target to study the config: the shared defaults `eq_sink → combine_sink` are unsafe with the combine allowlist. The activator writes a live drop-in even without `--install`; switching services can restart the graph twice. |
| Host policy and triage | `wireplumber-profile.etc.pb:9–63,109–130` pins WEILIANG to output-only after capture-side `-ENOSPC`; a separate documentation-only rules file is not linked. The host incident notes also describe a restart regression from an empty `update-props` rule. `audio-doctor.etc.pb:19–100` inspects services, kernel signals and graph state but **plays a tone**; consumption is not acoustic proof. Its `audio-recover` sibling can suspend, rebind host-specific USB/PCI devices, and restart daemons. Neither is the observer's default workflow. |

### The actual 5.1 router and its lineage

- **Vendored source:** `pw-surround.etc.pb:24–69` stages `files/pw-surround/{surround-51-gen.js,surround-51-activate,surround-51-wire}`; an `/etc/opt/pw-surround-main` staging tree exists. `surround-51-gen.js:107–247` emits a `libpipewire-module-filter-chain` graph with `surround_51_input` and `surround_51_output`, six positions `FL FR FC LFE RL RR`, optional front/rear highpass, front/center mixing, and a configurable sub mix. `surround-51-wire:13–106` selects the first visible `playback_FL` in each configured fallback list and uses `pw-link` for explicit routing: FL/RL to BS5P or fallback R/L; FR/RR to FiiO L/R; FC to both Dell inputs and LFE to both X-Fi inputs. This is six-channel routing **over stereo devices**, not an X-Fi six-channel hardware profile or the stereo combine fan-out.
- **Standalone source:** Compfuzor `0796003be48d` added `pw-surrounded.src.pb:12–45`, which clones GitHub and stages a user oneshot (`node {{SRC}}/surround-51-activate.ts --install`, `SYSTEMD_LINK: False`). In `~/s/pw-surrounded`, `bbfa734f2547` imports the three scripts, `7988fd3e1104` ports them to TypeScript, and inspected HEAD is `159632b1cf1b581e995c7b7fd1164e4a1e14239d`. `git@github.com:rektide/pw-surrounded` and `tngl:jauntywunderkind.bsky.social/pw-surrounded` are remotes of the same project. `pw-surrounded.ts` is empty at that revision; the Gunshi CLI is planning, not an implemented replacement. The user service was not installed in the observed session.
- **Before reuse:** Both Compfuzor surround declarations changed the FiiO target to `.iec958-stereo` in `2390eb1640de`; standalone `surround-51-wire.ts:8–11` and the observed graph use `.analog-stereo`. Inventory actual node/port names rather than assuming either suffix. The wire script can skip missing devices and still report completion; it removes auto-links only to resolved targets, so check the final route. Activators write live config even without `--install`; `--install` restarts PipeWire, including when invoked by the oneshot tied to PipeWire. Verify restart behavior before enabling that unit. The safe source-only fixture is `node files/pw-surround/surround-51-gen.js` from the Compfuzor root, with output directed to scratch. Inspect the channel map and mixer before using it: the JS graph references `copy_FC2:Out` for the right front but its declared inputs bind FC only to `copy_FC:In`; do not assume symmetric audible center mixing without testing it.

## First exercise

As the desktop user, save one `pw-dump` snapshot and take a short native Profiler capture on the existing graph, with no new stream, config install, restart, or rewiring. Use a `combine`-filtered capture for compact output, then an unfiltered window to see the PCI driver and actual hardware followers; compare with `pw-top` and the snapshot. The acceptance check is identifying the combine sink, matching each fan stream to its hardware link and driver group, and distinguishing the separate `hex` capture group. Match registry IDs only within the same graph lifetime. If there are no activation samples, check profiler availability and whether the graph is active before diagnosing silence. Local snapshots used here are under ignored `.test-agent/pipewire-tracing/`.

For the USB join, use observed ALSA card/PCM properties and `/proc/asound/cardN/usbbus` → sysfs `busnum/devnum` as in [`isols-alsa`](/audio/linux/src/lib.rs), not profile suffixes, USB product names or PipeWire IDs. Keep graph wait/busy time and xruns separate from configured ALSA PCM and selected USB endpoint demand. None measures wire occupancy, admission headroom or acoustic latency. Try 5.1 separately only after the baseline works, first as a generated fixture and later on an explicitly selected test graph.
