use pipewire_native::{
    permission::PermissionBits,
    properties::Properties,
    proxy::{
        HasProxy, ProxyEvents,
        node::{Node, NodeChangeMask, NodeEvents},
        registry::{Registry, RegistryEvents},
    },
    types::interface,
};
use pipewire_native_spa::{
    param::{
        ParamInfoFlags, ParamType,
        format::{Format, MediaSubtype, MediaType},
    },
    pod::{
        Pod, RawPod, RawPodOwned,
        parser::Parser,
        types::{Choice, Id, ObjectType},
    },
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct DeviceNode {
    id: u32,
    serial: Option<u64>,
    name: String,
    description: Option<String>,
    device_id: u32,
    direction: &'static str,
    version: u32,
    can_query: bool,
}

impl DeviceNode {
    fn discover(id: u32, permissions: PermissionBits, version: u32, props: &Properties, filter: &str) -> Option<Self> {
        let direction = match props.get("media.class")? {
            "Audio/Sink" => "playback",
            "Audio/Source" => "capture",
            _ => return None,
        };
        let name = props.get("node.name")?;
        if !name.contains(filter) || props.get_bool("node.virtual") == Some(true) {
            return None;
        }
        Some(Self {
            id,
            serial: props.get_u64("object.serial"),
            name: name.to_owned(),
            description: props.get("node.description").map(str::to_owned),
            device_id: props.get_u32("device.id")?,
            direction,
            version,
            can_query: permissions.contains(PermissionBits::READ | PermissionBits::EXECUTE),
        })
    }
}

#[derive(Default, Serialize)]
struct AudioFormat {
    format: Option<&'static str>,
    bit_depth: Option<u8>,
    rate_hz: Option<u32>,
    channels: Option<u32>,
}

fn fixed<T>(pod: RawPod<'_>) -> Option<T>
where
    T: Pod<DecodesTo = T>,
    Choice<T>: Pod<DecodesTo = Choice<T>>,
{
    pod.decode::<T>().ok().or_else(|| match pod.decode::<Choice<T>>().ok()? {
        Choice::None(value) => Some(value),
        _ => None,
    })
}

fn audio_format(pod: &RawPodOwned) -> Option<AudioFormat> {
    Parser::new(pod.data())
        .pop_object_raw(|props, ty, id: ParamType| {
            if ty != ObjectType::Format || id != ParamType::Format {
                return Ok(None);
            }
            let positive_int = |pod| fixed::<i32>(pod).and_then(|n| u32::try_from(n).ok()).filter(|n| *n != 0);
            let mut media = None;
            let mut subtype = None;
            let mut out = AudioFormat::default();
            while let Some((key, _, pod)) = props.pop_property()? {
                match Format::try_from(key) {
                    Ok(Format::MediaType) => media = fixed::<Id<u32>>(pod).map(|id| id.0),
                    Ok(Format::MediaSubtype) => subtype = fixed::<Id<u32>>(pod).map(|id| id.0),
                    Ok(Format::AudioFormat) => {
                        let sample = fixed::<Id<u32>>(pod).and_then(|id| sample_format(id.0));
                        out.format = sample.map(|(name, _)| name);
                        out.bit_depth = sample.and_then(|(_, bits)| bits);
                    }
                    Ok(Format::AudioRate) => out.rate_hz = positive_int(pod),
                    Ok(Format::AudioChannels) => out.channels = positive_int(pod),
                    _ => {}
                }
            }
            Ok((media == Some(MediaType::Audio as u32) && subtype == Some(MediaSubtype::Raw as u32)).then_some(out))
        })
        .ok()?
        .0
}

fn sample_format(id: u32) -> Option<(&'static str, Option<u8>)> {
    // Wire IDs from SPA's param/audio/raw.h; names follow pw-dump. The
    // nominal sample depth is not the container width (notably S24_32).
    let (name, bits) = match id {
        0x101 => ("S8", 8),
        0x102 => ("U8", 8),
        0x103 => ("S16LE", 16),
        0x104 => ("S16BE", 16),
        0x105 => ("U16LE", 16),
        0x106 => ("U16BE", 16),
        0x107 => ("S24_32LE", 24),
        0x108 => ("S24_32BE", 24),
        0x109 => ("U24_32LE", 24),
        0x10a => ("U24_32BE", 24),
        0x10b => ("S32LE", 32),
        0x10c => ("S32BE", 32),
        0x10d => ("U32LE", 32),
        0x10e => ("U32BE", 32),
        0x10f => ("S24LE", 24),
        0x110 => ("S24BE", 24),
        0x111 => ("U24LE", 24),
        0x112 => ("U24BE", 24),
        0x113 => ("S20LE", 20),
        0x114 => ("S20BE", 20),
        0x115 => ("U20LE", 20),
        0x116 => ("U20BE", 20),
        0x117 => ("S18LE", 18),
        0x118 => ("S18BE", 18),
        0x119 => ("U18LE", 18),
        0x11a => ("U18BE", 18),
        0x11b => ("F32LE", 32),
        0x11c => ("F32BE", 32),
        0x11d => ("F64LE", 64),
        0x11e => ("F64BE", 64),
        0x11f => return Some(("ULAW", None)),
        0x120 => return Some(("ALAW", None)),
        0x201 => ("U8P", 8),
        0x202 => ("S16P", 16),
        0x203 => ("S24_32P", 24),
        0x204 => ("S32P", 32),
        0x205 => ("S24P", 24),
        0x206 => ("F32P", 32),
        0x207 => ("F64P", 64),
        0x208 => ("S8P", 8),
        _ => return None,
    };
    Some((name, Some(bits)))
}

#[derive(Default)]
struct Probe {
    readable_format: bool,
    format: Option<AudioFormat>,
}

#[derive(Serialize)]
struct Row<'a> {
    schema: u8,
    event: &'static str,
    node_id: u32,
    object_serial: Option<u64>,
    node_name: &'a str,
    description: Option<&'a str>,
    device_id: u32,
    direction: &'static str,
    #[serde(flatten)]
    audio: &'a AudioFormat,
}

pub(super) fn snapshot(registry: &Registry, filter: String, sync: impl Fn() -> io::Result<()>, mut out: impl Write) -> io::Result<()> {
    let visible = Arc::new(Mutex::new(BTreeMap::new()));
    let (added, removed) = (visible.clone(), visible.clone());
    let hook = registry.add_listener(RegistryEvents {
        global: Some(Box::new(move |id, permissions, ty, version, props| {
            if ty == interface::NODE
                && let Some(node) = DeviceNode::discover(id, permissions, version, props, &filter)
            {
                added.lock().unwrap().insert(id, node);
            }
        })),
        global_remove: Some(Box::new(move |id| {
            removed.lock().unwrap().remove(&id);
        })),
    });
    let result = (|| {
        sync()?;
        let nodes: Vec<_> = visible.lock().unwrap().values().cloned().collect();
        let mut probes = BTreeMap::new();
        for device in &nodes {
            if !device.can_query {
                continue;
            }
            let node = registry
                .bind(device.id, interface::NODE, device.version.min(3))?
                .downcast::<Node>()
                .ok_or_else(|| io::Error::other("unexpected Node proxy type"))?;
            let probe = Arc::new(Mutex::new(Probe::default()));
            let (info, param) = (probe.clone(), probe.clone());
            let failed = probe.clone();
            node.proxy().add_listener(ProxyEvents {
                error: Some(Box::new(move |_, _, _| *failed.lock().unwrap() = Probe::default())),
                ..Default::default()
            });
            node.add_listener(NodeEvents {
                info: Some(Box::new(move |n| {
                    if n.mask.contains(NodeChangeMask::PARAMS) {
                        info.lock().unwrap().readable_format = n
                            .params
                            .iter()
                            .any(|(id, flags)| *id == ParamType::Format && flags.contains(ParamInfoFlags::READ));
                    }
                })),
                param: Some(Box::new(move |_, id, _, _, pod| {
                    if id == ParamType::Format {
                        param.lock().unwrap().format = audio_format(pod);
                    }
                })),
            });
            probes.insert(device.id, (node, probe));
        }
        if !probes.is_empty() {
            sync()?;
            let mut queried = false;
            for (id, (node, probe)) in &probes {
                if visible.lock().unwrap().contains_key(id) && probe.lock().unwrap().readable_format {
                    node.enum_params(0, Some(ParamType::Format), 0, 1, None)?;
                    queried = true;
                }
            }
            if queried {
                sync()?;
            }
        }
        let default = AudioFormat::default();
        let visible = visible.lock().unwrap();
        for node in nodes {
            if !visible
                .get(&node.id)
                .is_some_and(|current| current.serial == node.serial && current.name == node.name)
            {
                continue;
            }
            let probe = probes.get(&node.id).map(|(_, probe)| probe.lock().unwrap());
            serde_json::to_writer(
                &mut out,
                &Row {
                    schema: 1,
                    event: "device_format",
                    node_id: node.id,
                    object_serial: node.serial,
                    node_name: &node.name,
                    description: node.description.as_deref(),
                    device_id: node.device_id,
                    direction: node.direction,
                    audio: probe
                        .as_ref()
                        .filter(|p| p.readable_format)
                        .and_then(|p| p.format.as_ref())
                        .unwrap_or(&default),
                },
            )?;
            out.write_all(b"\n")?;
        }
        out.flush()
    })();
    registry.remove_listener(hook);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewire_native_spa::pod::{builder::Builder, types::PropertyFlags};
    use serde_json::{json, to_value};

    fn format_pod(param: ParamType, subtype: MediaSubtype, sample: u32, rate: impl Pod) -> RawPodOwned {
        let mut bytes = [0; 256];
        let flags = PropertyFlags::empty;
        let data = Builder::new(&mut bytes)
            .push_object(ObjectType::Format, param, |o| {
                o.push_property(Format::MediaType, flags(), Id(MediaType::Audio as u32))
                    .push_property(Format::MediaSubtype, flags(), Id(subtype as u32))
                    .push_property(Format::AudioFormat, flags(), Id(sample))
                    .push_property(Format::AudioRate, flags(), rate)
                    .push_property(Format::AudioChannels, flags(), 2i32)
            })
            .build()
            .unwrap();
        RawPodOwned::wrap(data.to_vec()).unwrap()
    }

    #[test]
    fn reports_nominal_depth_rather_than_container_width() {
        for (id, name, bits) in [(0x103, "S16LE", 16), (0x107, "S24_32LE", 24), (0x10f, "S24LE", 24), (0x11b, "F32LE", 32)] {
            let pod = format_pod(ParamType::Format, MediaSubtype::Raw, id, 96_000i32);
            assert_eq!(
                to_value(audio_format(&pod).unwrap()).unwrap(),
                json!({"format":name, "bit_depth":bits, "rate_hz":96000, "channels":2})
            );
        }
    }

    #[test]
    fn keeps_unknown_fields_null_and_does_not_use_capabilities_or_codec_formats() {
        let raw = |sample, rate| format_pod(ParamType::Format, MediaSubtype::Raw, sample, rate);
        assert_eq!(audio_format(&raw(0x9999, Choice::None(48_000i32))).unwrap().rate_hz, Some(48000));
        let range = Choice::Range {
            default: 48_000i32,
            min: 44_100,
            max: 96_000,
        };
        assert_eq!(
            to_value(audio_format(&raw(0x9999, range)).unwrap()).unwrap(),
            json!({"format":null, "bit_depth":null, "rate_hz":null, "channels":2})
        );
        assert_eq!(audio_format(&raw(0x11f, Choice::None(0))).unwrap().bit_depth, None);
        assert!(audio_format(&format_pod(ParamType::EnumFormat, MediaSubtype::Raw, 0x103, 48_000i32)).is_none());
        assert!(audio_format(&format_pod(ParamType::Format, MediaSubtype::Iec958, 0x103, 48_000i32)).is_none());
        assert_eq!(
            to_value(AudioFormat::default()).unwrap(),
            json!({"format":null, "bit_depth":null, "rate_hz":null, "channels":null})
        );
    }

    #[test]
    fn selects_only_matching_device_nodes() {
        let mut props = Properties::new_vec(vec![
            ("node.name".into(), "alsa_input.usb-mic".into()),
            ("media.class".into(), "Audio/Source".into()),
            ("device.id".into(), "7".into()),
        ]);
        let perms = PermissionBits::READ | PermissionBits::EXECUTE;
        let node = DeviceNode::discover(42, perms, 3, &props, "usb").unwrap();
        assert_eq!((node.id, node.device_id, node.direction, node.can_query), (42, 7, "capture", true));
        assert!(!DeviceNode::discover(42, PermissionBits::READ, 3, &props, "").unwrap().can_query);
        assert!(DeviceNode::discover(42, perms, 3, &props, "pci").is_none());
        props.set("node.virtual", "true".into());
        assert!(DeviceNode::discover(42, perms, 3, &props, "").is_none());
        props.unset("node.virtual");
        props.unset("device.id");
        assert!(DeviceNode::discover(42, perms, 3, &props, "").is_none());
    }
}
