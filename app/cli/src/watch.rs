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
