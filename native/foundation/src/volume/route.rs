//! A finite graph snapshot pins volume feedback to the output actually in use.
//! Node names survive codec changes; serials detect replacement during a write.
use crate::{Result, invalid, process};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};

#[derive(Default, Deserialize)]
struct Properties {
    #[serde(rename = "node.name", default)]
    name: String,
    #[serde(rename = "node.description", default)]
    description: String,
    #[serde(rename = "media.class", default)]
    class: String,
    #[serde(rename = "node.virtual", default)]
    virtual_node: Value,
    #[serde(rename = "object.serial", default)]
    serial: Value,
    #[serde(rename = "client.id", default)]
    client: Value,
    #[serde(rename = "api.bluez5.codec", default)]
    codec: String,
    #[serde(rename = "api.bluez5.profile", default)]
    profile: String,
    #[serde(rename = "device.api", default)]
    device_api: String,
    #[serde(rename = "monitor.channel-volumes", default)]
    monitor_volume: Value,
}

#[derive(Clone, Default, Deserialize)]
pub(super) struct Volumes {
    #[serde(rename = "channelVolumes", default)]
    channels: Vec<f64>,
    #[serde(rename = "softVolumes", default)]
    soft: Vec<f64>,
    #[serde(default)]
    mute: bool,
}

#[derive(Default, Deserialize)]
struct Parameters {
    #[serde(rename = "Props", default)]
    props: Vec<Volumes>,
}

#[derive(Default, Deserialize)]
struct Info {
    #[serde(default)]
    cookie: Option<u64>,
    #[serde(default)]
    props: Properties,
    #[serde(default)]
    state: String,
    #[serde(default)]
    params: Parameters,
    #[serde(rename = "output-node-id", default)]
    output: Option<u32>,
    #[serde(rename = "input-node-id", default)]
    input: Option<u32>,
}

#[derive(Deserialize)]
struct Metadata {
    key: String,
    #[serde(default)]
    value: Value,
}

#[derive(Deserialize)]
struct Object {
    id: u32,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    info: Info,
    #[serde(default)]
    metadata: Vec<Metadata>,
}

pub(super) struct Graph {
    objects: Vec<Object>,
}

#[derive(Clone)]
pub(super) struct Output {
    pub name: String,
    serial: u64,
    cookie: Option<u64>,
    volumes: Volumes,
}

fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn flag(value: &Value) -> bool {
    value == true || value == "true"
}

impl Object {
    fn sink(&self) -> bool {
        self.kind == "PipeWire:Interface:Node" && self.info.props.class == "Audio/Sink"
    }

    fn physical_sink(&self) -> bool {
        self.sink() && !flag(&self.info.props.virtual_node)
    }

    fn output(&self) -> Result<Output> {
        if self.info.props.name.is_empty()
            || self.info.props.name.starts_with(['-', '@'])
            || self
                .info
                .props
                .name
                .bytes()
                .all(|byte| byte.is_ascii_digit())
            || self.info.props.name.chars().any(char::is_control)
        {
            return Err(invalid("Playback output name is missing or invalid"));
        }
        let output = Output {
            name: self.info.props.name.clone(),
            serial: number(&self.info.props.serial)
                .ok_or_else(|| invalid("Playback output serial is missing"))?,
            cookie: None,
            volumes: self
                .info
                .params
                .props
                .iter()
                .find(|props| !props.channels.is_empty())
                .cloned()
                .ok_or_else(|| invalid("Playback output volume is unavailable"))?,
        };
        output.percentages()?;
        Ok(output)
    }
}

impl Output {
    fn percentages(&self) -> Result<Vec<f64>> {
        if self.volumes.channels.is_empty()
            || self.volumes.channels.len() > 64
            || self
                .volumes
                .channels
                .iter()
                .any(|value| !value.is_finite() || !(0.0..=1000.0).contains(value))
        {
            return Err(invalid("Playback channel volume is invalid"));
        }
        // PipeWire stores linear gain; WirePlumber/Pulse show its cubic-root
        // perceptual value. Reading raw gain as a percentage gives wrong OSDs.
        Ok(self
            .volumes
            .channels
            .iter()
            .map(|value| value.cbrt() * 100.0)
            .collect())
    }

    pub fn reading(&self) -> Result<(u32, bool)> {
        Ok((
            self.percentages()?
                .into_iter()
                .fold(0.0_f64, f64::max)
                .round_ties_even() as u32,
            self.volumes.mute,
        ))
    }

    pub fn levels(&self, up: bool) -> Result<Vec<String>> {
        let values = self.percentages()?;
        let maximum = values.iter().copied().fold(0.0_f64, f64::max);
        let target = (maximum + if up { 3.0 } else { -3.0 }).clamp(0.0, 100.0);
        Ok(values
            .iter()
            .map(|value| {
                let next = if maximum == 0.0 {
                    target
                } else {
                    value / maximum * target
                };
                format!("{next:.6}%")
            })
            .collect())
    }

    pub fn verify(&self, after: &Self, up: bool) -> Result<(u32, bool)> {
        if self.name != after.name
            || self.serial != after.serial
            || self.cookie != after.cookie
            || self.volumes.channels.len() != after.volumes.channels.len()
        {
            return Err(invalid(
                "Playback output changed during volume adjustment; retry on the new output",
            ));
        }
        let before = self.percentages()?.into_iter().fold(0.0_f64, f64::max);
        let actual = after.percentages()?.into_iter().fold(0.0_f64, f64::max);
        let target = (before + if up { 3.0 } else { -3.0 }).clamp(0.0, 100.0);
        // Bluetooth absolute volume is quantized (commonly 127 steps). Allow a
        // quantization step, but never present unchanged 3% writes as success.
        if (actual - target).abs() > 1.5
            || (target - before).abs() >= 2.0 && (actual - before).abs() < 0.5
        {
            return Err(invalid(
                "Playback volume write was not reflected by the audio service; inspect foundation volume diagnose",
            ));
        }
        after.reading()
    }
}

impl Graph {
    fn output(&self, node: &Object) -> Result<Output> {
        let mut output = node.output()?;
        output.cookie = Some(
            self.objects
                .iter()
                .find(|object| object.kind == "PipeWire:Interface:Core")
                .and_then(|object| object.info.cookie)
                .ok_or_else(|| invalid("Audio service identity is unavailable"))?,
        );
        Ok(output)
    }

    pub fn read() -> Result<Self> {
        let output = process::checked_capture(
            &["pw-dump".to_owned()],
            Duration::from_secs(3),
            2 * 1024 * 1024,
        )?;
        Self::parse(&output.stdout)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            objects: serde_json::from_slice(bytes)?,
        })
    }

    fn default_name(&self) -> Result<&str> {
        self.objects
            .iter()
            .flat_map(|object| &object.metadata)
            .find(|entry| entry.key == "default.audio.sink")
            .and_then(|entry| entry.value["name"].as_str())
            .ok_or_else(|| invalid("Default playback output is unavailable"))
    }

    fn reachable(&self, start: u32) -> BTreeSet<u32> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            for link in &self.objects {
                if link.kind == "PipeWire:Interface:Link"
                    && link.info.output == Some(id)
                    && let Some(input) = link.info.input
                {
                    pending.push(input);
                }
            }
            // A monitor-fed DSP has separate capture and playback nodes owned
            // by one client. Follow that bridge without changing its links.
            if let Some(node) = self.objects.iter().find(|node| node.id == id)
                && node.info.props.class.starts_with("Stream/Input/Audio")
                && let Some(client) = number(&node.info.props.client)
            {
                pending.extend(self.objects.iter().filter_map(|other| {
                    (number(&other.info.props.client) == Some(client)
                        && other.info.props.class.starts_with("Stream/Output/Audio"))
                    .then_some(other.id)
                }));
            }
        }
        seen
    }

    pub fn selected(&self) -> Result<Output> {
        let default_name = self.default_name()?;
        let defaults: Vec<_> = self
            .objects
            .iter()
            .filter(|node| node.sink() && node.info.props.name == default_name)
            .collect();
        let [default] = defaults.as_slice() else {
            return Err(invalid(
                "Default playback output disappeared or is ambiguous",
            ));
        };
        let physical: Vec<_> = self
            .objects
            .iter()
            .filter(|node| node.physical_sink())
            .collect();
        let active: Vec<_> = physical
            .iter()
            .copied()
            .filter(|node| node.info.state == "running")
            .collect();
        if default.physical_sink() {
            // An application can remain pinned to another output after the
            // default changes. Control that sole active path, not an idle sink.
            if default.info.state != "running"
                && let [playing] = active.as_slice()
            {
                return self.output(playing);
            }
            if default.info.state != "running" && active.len() > 1 {
                return Err(invalid(
                    "Playback uses several outputs; select the intended default output first",
                ));
            }
            return self.output(default);
        }
        let reachable = self.reachable(default.id);
        let downstream: Vec<_> = physical
            .iter()
            .copied()
            .filter(|node| reachable.contains(&node.id))
            .collect();
        if let [output] = downstream.as_slice() {
            return self.output(output);
        }
        if downstream.is_empty() {
            if let [output] = active.as_slice() {
                return self.output(output);
            }
            if active.is_empty()
                && let [output] = physical.as_slice()
            {
                return self.output(output);
            }
        }
        Err(invalid(
            "Effects playback output is not ready or is ambiguous; keep the effects route and select its output",
        ))
    }

    pub fn named(&self, name: &str) -> Result<Output> {
        let matches: Vec<_> = self
            .objects
            .iter()
            .filter(|node| node.sink() && node.info.props.name == name)
            .collect();
        let [node] = matches.as_slice() else {
            return Err(invalid(
                "Playback output disappeared during volume adjustment; retry after reconnecting",
            ));
        };
        self.output(node)
    }

    pub fn diagnose(&self) -> Value {
        let selected = self.selected();
        let sinks: Vec<_> = self.objects.iter().filter(|node| node.sink()).map(|node| {
            json!({
                "name": node.info.props.name, "description": node.info.props.description,
                "serial": number(&node.info.props.serial), "state": node.info.state,
                "virtual": flag(&node.info.props.virtual_node),
                "codec": node.info.props.codec, "profile": node.info.props.profile,
                "device_api": node.info.props.device_api,
                "monitor_channel_volumes": node.info.props.monitor_volume,
                "linear_channel_volumes": node.info.params.props.iter().find(|props| !props.channels.is_empty()).map(|props| &props.channels),
                "software_linear_volumes": node.info.params.props.iter().find(|props| !props.channels.is_empty()).map(|props| &props.soft),
                "volume": node.output().and_then(|output| output.reading()).ok().map(|(percent, muted)| json!({"percent": percent, "muted": muted})),
            })
        }).collect();
        let streams: Vec<_> = self.objects.iter().filter(|node| node.info.props.class.starts_with("Stream/Output/Audio")).map(|node| {
            let reachable = self.reachable(node.id);
            json!({"name": node.info.props.name, "state": node.info.state, "outputs": self.objects.iter().filter(|sink| sink.sink() && reachable.contains(&sink.id)).map(|sink| &sink.info.props.name).collect::<Vec<_>>()})
        }).collect();
        json!({
            "default_sink": self.default_name().ok(),
            "selected_sink": selected.as_ref().ok().map(|output| &output.name),
            "error": selected.as_ref().err().map(ToString::to_string),
            "sinks": sinks, "playback_streams": streams,
            "verification": "audio-service-readback-only",
            "audible_loudness_verified": false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(id: u32, name: &str, running: bool, virtual_node: bool, volume: f64) -> Value {
        json!({"id": id, "type": "PipeWire:Interface:Node", "info": {
            "state": if running {"running"} else {"suspended"},
            "props": {"node.name": name, "object.serial": id + 1000, "media.class": "Audio/Sink", "node.virtual": virtual_node},
            "params": {"Props": [{"channelVolumes": [volume.powi(3), volume.powi(3)], "mute": false}]}
        }})
    }

    fn graph(default: &str, mut nodes: Vec<Value>) -> Graph {
        nodes.push(json!({"id": 0, "type": "PipeWire:Interface:Core", "info": {"cookie": 1234}}));
        nodes.push(json!({"id": 1, "type": "PipeWire:Interface:Metadata", "metadata": [{"key": "default.audio.sink", "value": {"name": default}}]}));
        Graph::parse(&serde_json::to_vec(&nodes).unwrap()).unwrap()
    }

    #[test]
    fn wrong_idle_default_uses_actual_playback_without_moving_streams() {
        let g = graph(
            "speakers",
            vec![
                sink(10, "speakers", false, false, 0.8),
                sink(20, "earbuds", true, false, 0.4),
            ],
        );
        assert_eq!(g.selected().unwrap().name, "earbuds");
    }

    #[test]
    fn effects_monitor_routes_to_physical_output_without_changing_eq() {
        let g = graph(
            "jamesdsp_sink",
            vec![
                sink(10, "jamesdsp_sink", true, true, 1.0),
                sink(20, "earbuds", true, false, 0.4),
            ],
        );
        assert_eq!(g.selected().unwrap().name, "earbuds");
        assert_eq!(g.default_name().unwrap(), "jamesdsp_sink");
    }

    #[test]
    fn ambiguous_effects_outputs_fail_instead_of_showing_unrelated_volume() {
        let g = graph(
            "jamesdsp_sink",
            vec![
                sink(10, "jamesdsp_sink", true, true, 1.0),
                sink(20, "earbuds", true, false, 0.4),
                sink(30, "speakers", true, false, 0.7),
            ],
        );
        assert!(g.selected().is_err());
    }

    #[test]
    fn dsp_capture_playback_bridge_selects_linked_output() {
        let g = graph(
            "jamesdsp_sink",
            vec![
                sink(10, "jamesdsp_sink", true, true, 1.0),
                sink(20, "earbuds", true, false, 0.4),
                sink(30, "speakers", true, false, 0.7),
                json!({"id": 40, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Input/Audio", "client.id": 7}}}),
                json!({"id": 41, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Output/Audio", "client.id": 7}}}),
                json!({"id": 50, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 10, "input-node-id": 40}}),
                json!({"id": 51, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 41, "input-node-id": 20}}),
            ],
        );
        assert_eq!(g.selected().unwrap().name, "earbuds");
    }

    #[test]
    fn replaced_sink_and_unchanged_absolute_volume_are_not_success() {
        let g = graph("earbuds", vec![sink(20, "earbuds", true, false, 0.4)]);
        let before = g.selected().unwrap();
        assert!(before.verify(&before, true).is_err());
        let after = graph("earbuds", vec![sink(21, "earbuds", true, false, 0.43)])
            .selected()
            .unwrap();
        assert!(before.verify(&after, true).is_err());
        let quantized = graph("earbuds", vec![sink(20, "earbuds", true, false, 0.433)])
            .selected()
            .unwrap();
        assert_eq!(before.verify(&quantized, true).unwrap(), (43, false));
        let mut restarted = quantized.clone();
        restarted.cookie = Some(5678);
        assert!(before.verify(&restarted, true).is_err());
    }

    #[test]
    fn perceptual_steps_cap_and_channel_balance_match_osd() {
        let mut output = graph("earbuds", vec![sink(20, "earbuds", false, false, 0.98)])
            .selected()
            .unwrap();
        output.volumes.channels[0] = 0.49_f64.powi(3);
        assert_eq!(output.levels(true).unwrap(), ["50.000000%", "100.000000%"]);
        assert_eq!(output.reading().unwrap(), (98, false));
        output.volumes.channels = vec![0.0, 0.0];
        assert_eq!(output.levels(true).unwrap(), ["3.000000%", "3.000000%"]);
        assert_eq!(output.levels(false).unwrap(), ["0.000000%", "0.000000%"]);
    }

    #[test]
    fn missing_metadata_and_malformed_channels_are_rejected() {
        assert!(Graph::parse(b"[]").unwrap().selected().is_err());
        assert!(Graph::parse(b"{}").is_err());
        let mut output = graph("earbuds", vec![sink(20, "earbuds", false, false, 0.4)])
            .selected()
            .unwrap();
        output.volumes.channels = vec![f64::NAN];
        assert!(output.levels(true).is_err());
        output.volumes.channels = vec![-1.0];
        assert!(output.reading().is_err());
    }

    #[test]
    fn pulse_aliases_and_numeric_names_cannot_be_mistaken_for_stable_names() {
        for name in ["@DEFAULT_SINK@", "20", "--help", "bad\nname"] {
            assert!(
                graph(name, vec![sink(20, name, false, false, 0.4)])
                    .selected()
                    .is_err()
            );
        }
    }
}
