use crate::{
    Sample,
    output::{Output, literal},
    report,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

#[derive(Serialize)]
struct Change<'a, T> {
    event: &'static str,
    before: Option<&'a T>,
    after: Option<&'a T>,
}

fn diff<K: Ord, T: PartialEq + Serialize>(
    out: &mut Output<'_>,
    kind: &str,
    before: &BTreeMap<K, &T>,
    after: &BTreeMap<K, &T>,
    describe: impl Fn(&T) -> String,
) -> io::Result<()> {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    for k in keys {
        let a = before.get(k).copied();
        let b = after.get(k).copied();
        if a == b {
            continue;
        }
        let event = match (a, b) {
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            _ => "changed",
        };
        out.row(kind, Change { event, before: a, after: b }, || match (a, b) {
            (Some(old), Some(new)) => format!("{kind} {event}\n  was: {}\n  now: {}", describe(old), describe(new)),
            _ => format!("{kind} {event}: {}", describe(a.or(b).unwrap())),
        })?;
    }
    Ok(())
}

pub fn changes(out: &mut Output<'_>, index: u64, old: &Sample, new: &Sample) -> io::Result<()> {
    out.sample = Some(index);
    if index == 1 {
        out.row("watch_start", (), || "Watching selected USB settings and nominal PCM (Ctrl-C to stop)".into())?;
    }
    diff(
        out,
        "device_change",
        &old.usb.devices.iter().collect(),
        &new.usb.devices.iter().collect(),
        |d| {
            let mut description = report::device(d);
            for ep in &d.endpoints {
                description.push_str("\n    ");
                description.push_str(&report::endpoint(ep));
            }
            description
        },
    )?;
    fn streams(s: &Sample) -> BTreeMap<(&str, &str, &str), &isols_alsa::Stream> {
        s.streams.iter().map(|v| ((v.path.as_str(), v.pcm.as_str(), v.direction.as_str()), v)).collect()
    }
    diff(out, "pcm_change", &streams(old), &streams(new), report::pcm)?;
    let warnings = |s: &Sample| s.usb.warnings.iter().cloned().collect::<BTreeSet<_>>();
    let a = warnings(old);
    let b = warnings(new);
    for (event, set, other) in [("added", &b, &a), ("cleared", &a, &b)] {
        for msg in set.difference(other) {
            out.row("warning_change", serde_json::json!({"event":event,"message":msg}), || {
                format!("warning {event}: {}", literal(msg))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use isols_usb::Snapshot;
    use serde_json::{Value, json};

    fn selected(packet: u16) -> Snapshot {
        serde_json::from_value(json!({"warnings":[],"devices":{"1-3":{
            "path":"1-3","product":"DAC","speed_mbps":12.0,"complete":true,
            "endpoints":[{"configuration":1,"interface":1,"alternate":if packet == 582 {2} else {1},
                "address":1,"kind":"isochronous","bytes":packet,"interval_us":1000,
                "packet_bytes":packet,"transactions":1}]
        }}}))
        .unwrap()
    }

    #[test]
    fn rate_change_in_same_usb_setting_only_changes_nominal_pcm() {
        let stream = |rate| isols_alsa::Stream {
            path: "1-3".into(),
            direction: "playback".into(),
            pcm: "card4/pcm0p/sub0".into(),
            channels: 2,
            rate_hz: rate,
            format: "S24_3LE".into(),
            bytes_per_ms: Some(f64::from(rate) * 6. / 1000.),
        };
        let sample = |rate| Sample {
            usb: selected(582),
            streams: vec![stream(rate)],
        };
        let mut bytes = Vec::new();
        changes(&mut Output::new(Format::Jsonl, &mut bytes), 2, &sample(48000), &sample(96000)).unwrap();
        let change: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(change["type"], "pcm_change");
        assert_eq!(change["data"]["before"]["bytes_per_ms"], 288.0);
        assert_eq!(change["data"]["after"]["bytes_per_ms"], 576.0);
    }

    #[test]
    fn alternate_switch_preserves_both_settings_and_detach_preserves_last_seen() {
        let old = Sample {
            usb: selected(294),
            ..Sample::default()
        };
        let new = Sample {
            usb: selected(582),
            ..Sample::default()
        };
        let mut bytes = Vec::new();
        let mut out = Output::new(Format::Jsonl, &mut bytes);
        changes(&mut out, 2, &old, &new).unwrap();
        changes(&mut out, 3, &new, &Sample::default()).unwrap();
        let rows: Vec<Value> = std::str::from_utf8(&bytes).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["data"]["event"], "changed");
        assert_eq!(rows[0]["data"]["before"]["endpoints"][0]["bytes"], 294);
        assert_eq!(rows[0]["data"]["after"]["endpoints"][0]["bytes"], 582);
        assert_eq!(rows[1]["data"]["event"], "removed");
        assert_eq!(rows[1]["data"]["before"], rows[0]["data"]["after"]);
        assert!(rows[1]["data"]["after"].is_null());
    }
}
