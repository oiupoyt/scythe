//! What sound can be recorded at the moment, for the user to choose from.

use super::devices;

/// An input or output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// For `AudioSource::Device`.
    pub name: String,
    /// For people.
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recordable {
    /// The applications that play something, for `AudioSource::App`. Empty
    /// where recording one is not possible.
    pub applications: Vec<String>,
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

/// Lists the applications, outputs and inputs that can be recorded now. Asks
/// the sound server, which can take a second or two if it is slow.
pub fn recordable() -> Result<Recordable, String> {
    #[cfg(target_os = "linux")]
    match super::parec::server() {
        Some(super::parec::Server::PulseAudio) => {
            let sources = super::parec::output("pactl", &["list", "sources"]).ok_or("the sound server does not answer")?;
            return Ok(from_pactl(&sources));
        }
        Some(super::parec::Server::PipeWire) => {
            let (applications, nodes) = super::apps::list().map_err(|e| e.to_string())?;
            return Ok(from_pipewire(applications, nodes));
        }
        None => {}
    }
    // Without a sound server, and on Windows.
    let device = |name: String| Device { description: name.clone(), name };
    Ok(Recordable { inputs: devices::names().into_iter().map(device).collect(), ..Recordable::default() })
}

/// What plays on an output is recorded from its monitor.
#[cfg(target_os = "linux")]
fn from_pipewire(applications: Vec<String>, nodes: Vec<super::apps::Node>) -> Recordable {
    let mut list = Recordable { applications, ..Recordable::default() };
    for node in nodes {
        let super::apps::Node { class, name, description, .. } = node;
        if class.starts_with("Audio/Sink") || class == "Audio/Duplex" {
            list.outputs.push(Device { name: format!("{}.monitor", name), description: description.clone() });
        }
        if class.starts_with("Audio/Source") || class == "Audio/Duplex" {
            list.inputs.push(Device { name, description });
        }
    }
    list
}

/// Reads `pactl list sources`.
#[cfg(target_os = "linux")]
fn from_pactl(text: &str) -> Recordable {
    let mut list = Recordable::default();
    let mut name = "";
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("Name: ") {
            name = value;
        } else if let Some(value) = line.strip_prefix("Description: ") {
            let description = value.strip_prefix("Monitor of ").unwrap_or(value).to_string();
            let device = Device { name: name.to_string(), description };
            if name.ends_with(".monitor") { list.outputs.push(device) } else { list.inputs.push(device) }
        }
    }
    list
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn test_outputs_and_inputs_are_told_apart() {
        let text = "Source #0\n\tState: SUSPENDED\n\tName: alsa_output.pci.analog-stereo.monitor\n\tDescription: Monitor of Built-in Audio\n\
                    \tDriver: module-alsa-card.c\nSource #1\n\tName: alsa_input.usb-Yeti\n\tDescription: Yeti Stereo Microphone\n";
        let device = |name: &str, description: &str| Device { name: name.into(), description: description.into() };
        let list = from_pactl(text);
        assert_eq!(list.outputs, [device("alsa_output.pci.analog-stereo.monitor", "Built-in Audio")]);
        assert_eq!(list.inputs, [device("alsa_input.usb-Yeti", "Yeti Stereo Microphone")]);
    }
}
