//! Recording the sound of one application, through PipeWire.
//!
//! PipeWire can link what an application plays to any number of listeners. A
//! listener of our own is linked to everything the application plays, now and
//! later, so it does not matter when it starts or how often it restarts.

use super::convert::soft_limit;
use super::{CHANNELS, SAMPLE_RATE, Sink};
use crate::capture::Error;
use pipewire as pw;
use pw::link::Link;
use pw::spa;
use pw::types::ObjectType;
use spa::pod::Pod;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// An application being recorded. Ends when dropped.
pub(super) struct Recording {
    stop: pw::channel::Sender<()>,
    ended: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Recording {
    /// Whether the connection to PipeWire is gone. An application that ends
    /// does not count: it may come back.
    pub(super) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Records the application called `name` from now on, whether it is there yet
/// or not.
pub(super) fn start(name: &str, sink: Sink) -> Recording {
    let (stop, stopped) = pw::channel::channel();
    let ended = Arc::new(AtomicBool::new(false));
    let (name, done) = (name.to_string(), ended.clone());
    let thread = std::thread::spawn(move || {
        if let Err(e) = record(&name, sink, stopped) {
            eprintln!("Recording {} ended: {}", name, e);
        }
        done.store(true, Ordering::Relaxed);
    });
    Recording { stop, ended, thread: Some(thread) }
}

/// Which side of a stereo recording a port belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Both,
}

impl Side {
    /// `channel` is a PipeWire channel name, such as FL or RR.
    fn of(channel: &str) -> Self {
        match channel {
            "FL" | "RL" | "SL" | "FLC" | "TFL" | "TRL" => Self::Left,
            "FR" | "RR" | "SR" | "FRC" | "TFR" | "TRR" => Self::Right,
            _ => Self::Both,
        }
    }

    fn meets(self, other: Self) -> bool {
        self == other || self == Self::Both || other == Self::Both
    }
}

struct Port {
    node: u32,
    output: bool,
    side: Side,
}

/// Something PipeWire knows of that sounds or records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    /// What it is, as "Stream/Output/Audio" for an application that plays.
    pub(super) class: String,
    pub(super) name: String,
    pub(super) description: String,
    /// The application's name, if one made it.
    app: Option<String>,
    client: Option<u32>,
}

/// What PipeWire has told about itself.
#[derive(Default)]
struct Graph {
    /// The names of the programs connected to it.
    clients: HashMap<u32, String>,
    nodes: HashMap<u32, Node>,
    ports: HashMap<u32, Port>,
}

impl Graph {
    fn add<'a>(&mut self, id: u32, kind: &ObjectType, get: impl Fn(&str) -> Option<&'a str>) {
        let number = |key| get(key).and_then(|value| value.parse().ok());
        match kind {
            ObjectType::Client => {
                if let Some(name) = get("application.name") {
                    self.clients.insert(id, name.to_string());
                }
            }
            ObjectType::Node => {
                let (Some(class), Some(name)) = (get("media.class"), get("node.name")) else { return };
                self.nodes.insert(
                    id,
                    Node {
                        class: class.to_string(),
                        name: name.to_string(),
                        description: get("node.description").unwrap_or(name).to_string(),
                        app: get("application.name").map(str::to_string),
                        client: number("client.id"),
                    },
                );
            }
            ObjectType::Port => {
                let Some(node) = number("node.id") else { return };
                if get("port.monitor") == Some("true") {
                    return;
                }
                let channel = get("audio.channel").or_else(|| get("port.name")?.rsplit('_').next()).unwrap_or_default();
                self.ports.insert(id, Port { node, output: get("port.direction") == Some("out"), side: Side::of(channel) });
            }
            _ => {}
        }
    }

    fn remove(&mut self, id: u32) {
        self.clients.remove(&id);
        self.nodes.remove(&id);
        self.ports.remove(&id);
    }

    /// The application a node belongs to, if it is one that plays.
    fn playing_app<'a>(&'a self, node: &'a Node) -> Option<&'a str> {
        if node.class != "Stream/Output/Audio" {
            return None;
        }
        let client = || self.clients.get(&node.client?).map(String::as_str);
        node.app.as_deref().or_else(client)
    }

    /// The links it takes for `listener` to hear the application: pairs of
    /// ports, from and to.
    fn links(&self, app: &str, listener: u32) -> BTreeSet<(u32, u32)> {
        let plays = |port: &Port| {
            let node = self.nodes.get(&port.node);
            port.output && node.and_then(|node| self.playing_app(node)).is_some_and(|name| name.eq_ignore_ascii_case(app))
        };
        let mut links = BTreeSet::new();
        for (from, played) in self.ports.iter().filter(|(_, port)| plays(port)) {
            for (to, heard) in self.ports.iter().filter(|(_, port)| port.node == listener && !port.output) {
                if played.side.meets(heard.side) {
                    links.insert((*from, *to));
                }
            }
        }
        links
    }
}

/// Keeps a listener linked to an application.
struct Linker {
    app: String,
    graph: Graph,
    links: HashMap<(u32, u32), Link>,
    core: pw::core::CoreRc,
}

impl Linker {
    fn update(&mut self, listener: u32) {
        let wanted = self.graph.links(&self.app, listener);
        // Dropping a link removes it.
        self.links.retain(|link, _| wanted.contains(link));
        for (from, to) in wanted {
            if self.links.contains_key(&(from, to)) {
                continue;
            }
            let properties = pw::properties::properties! {
                "link.output.port" => from.to_string(),
                "link.input.port" => to.to_string(),
            };
            match self.core.create_object::<Link>("link-factory", &properties) {
                Ok(link) => {
                    self.links.insert((from, to), link);
                }
                Err(e) => eprintln!("Cannot listen to {}: {}", self.app, e),
            }
        }
    }
}

fn record(app: &str, sink: Sink, stopped: pw::channel::Receiver<()>) -> Result<(), Error> {
    crate::platform::library(c"libpipewire-0.3.so.0")?;
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let failed = Rc::new(RefCell::new(None));

    let (main, failure) = (mainloop.clone(), failed.clone());
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, _, message| {
            // Errors of a link come and go with the application's ports.
            if id == pw::core::PW_ID_CORE {
                *failure.borrow_mut() = Some(message.to_string());
                main.quit();
            }
        })
        .register();

    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "scythe-app-sound",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Music",
            // Left alone, it would be given the microphone.
            *pw::keys::NODE_AUTOCONNECT => "false",
            // Silence while the application does not play keeps the track in
            // step with the others.
            *pw::keys::NODE_ALWAYS_PROCESS => "true",
            "node.latency" => format!("960/{}", SAMPLE_RATE),
            // Not the volume some earlier stream was left at.
            "state.restore-props" => "false",
        },
    )?;
    let linker = Rc::new(RefCell::new(Linker { app: app.to_string(), graph: Graph::default(), core: core.clone(), links: HashMap::new() }));

    let on_state = linker.clone();
    let _stream_listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |stream, _, _, _| on_state.borrow_mut().update(stream.node_id()))
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
            let Some(bytes) = data.data().and_then(|bytes| bytes.get(offset..offset + size)) else { return };
            let samples = samples(bytes, sink.volume);
            if !samples.is_empty() {
                sink.levels.update(sink.meter, &samples);
                sink.out.offer(samples);
            }
        })
        .register()?;

    let registry = core.get_registry_rc()?;
    let (added, removed) = (linker.clone(), linker.clone());
    let (stream_added, stream_removed) = (stream.clone(), stream.clone());
    let _registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            let mut linker = added.borrow_mut();
            linker.graph.add(global.id, &global.type_, |key| global.props.and_then(|props| props.get(key)));
            linker.update(stream_added.node_id());
        })
        .global_remove(move |id| {
            let mut linker = removed.borrow_mut();
            linker.graph.remove(id);
            linker.update(stream_removed.node_id());
        })
        .register();

    let format = format()?;
    let mut params = [Pod::from_bytes(&format).ok_or("cannot describe the sound format")?];
    stream.connect(spa::utils::Direction::Input, None, pw::stream::StreamFlags::MAP_BUFFERS, &mut params)?;

    let main = mainloop.clone();
    let _stopped = stopped.attach(mainloop.loop_(), move |()| main.quit());
    mainloop.run();

    // The links go before the listener does. Otherwise the application can
    // be left waiting for it.
    {
        let mut linker = linker.borrow_mut();
        linker.graph = Graph::default();
        linker.links.clear();
    }
    let _ = stream.disconnect();
    match failed.take() {
        Some(message) => Err(message.into()),
        None => Ok(()),
    }
}

/// 48 kHz stereo in 32 bit floats, as a parameter for PipeWire.
fn format() -> Result<Vec<u8>, Error> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(SAMPLE_RATE);
    info.set_channels(u32::from(CHANNELS));
    let mut position = info.position();
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let object = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    let written = spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(object))
        .map_err(|e| format!("cannot describe the sound format: {:?}", e))?;
    Ok(written.0.into_inner())
}

fn samples(bytes: &[u8], volume: f32) -> Vec<f32> {
    bytes.chunks_exact(4).map(|sample| soft_limit(f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]) * volume)).collect()
}

/// How long PipeWire may take to say what there is.
const LIST_LIMIT: Duration = Duration::from_secs(2);

/// The names of the applications that play, and every other node.
pub(super) fn list() -> Result<(Vec<String>, Vec<Node>), Error> {
    crate::platform::library(c"libpipewire-0.3.so.0")?;
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let graph = Rc::new(RefCell::new(Graph::default()));
    let complete = Rc::new(RefCell::new(false));

    let registry = core.get_registry_rc()?;
    let found = graph.clone();
    let _registry_listener = registry
        .add_listener_local()
        .global(move |global| found.borrow_mut().add(global.id, &global.type_, |key| global.props.and_then(|props| props.get(key))))
        .register();
    let (main, done) = (mainloop.clone(), complete.clone());
    let _core_listener = core
        .add_listener_local()
        .done(move |id, _| {
            // Everything there is has been listed by now.
            if id == pw::core::PW_ID_CORE {
                *done.borrow_mut() = true;
                main.quit();
            }
        })
        .register();
    core.sync(0)?;
    let main = mainloop.clone();
    let limit = mainloop.loop_().add_timer(move |_| main.quit());
    let _ = limit.update_timer(Some(LIST_LIMIT), None);
    mainloop.run();
    if !*complete.borrow() {
        return Err("PipeWire does not answer".into());
    }
    let graph = graph.borrow();
    let mut nodes: Vec<Node> = graph.nodes.values().cloned().collect();
    nodes.sort_by(|a, b| a.description.cmp(&b.description));
    let apps: BTreeSet<&str> = graph.nodes.values().filter_map(|node| graph.playing_app(node)).collect();
    Ok((apps.into_iter().map(str::to_string).collect(), nodes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(graph: &mut Graph, id: u32, kind: ObjectType, properties: &[(&str, &'static str)]) {
        graph.add(id, &kind, |key| properties.iter().find(|(name, _)| *name == key).map(|(_, value)| *value));
    }

    fn port(graph: &mut Graph, id: u32, node: &'static str, direction: &'static str, channel: &'static str) {
        add(graph, id, ObjectType::Port, &[("node.id", node), ("port.direction", direction), ("audio.channel", channel)]);
    }

    fn app(graph: &mut Graph, id: u32, name: &'static str) {
        let properties = [("media.class", "Stream/Output/Audio"), ("node.name", "stream"), ("application.name", name)];
        add(graph, id, ObjectType::Node, &properties);
    }

    /// Our listener is node 1 with the ports 11 and 12.
    fn listening() -> Graph {
        let mut graph = Graph::default();
        add(&mut graph, 1, ObjectType::Node, &[("media.class", "Stream/Input/Audio"), ("node.name", "scythe-app-sound")]);
        port(&mut graph, 11, "1", "in", "FL");
        port(&mut graph, 12, "1", "in", "FR");
        graph
    }

    fn links(graph: &Graph, app: &str) -> Vec<(u32, u32)> {
        graph.links(app, 1).into_iter().collect()
    }

    #[test]
    fn test_only_the_application_asked_for_is_heard() {
        let mut graph = listening();
        app(&mut graph, 2, "Firefox");
        port(&mut graph, 21, "2", "out", "FL");
        port(&mut graph, 22, "2", "out", "FR");
        app(&mut graph, 3, "Discord");
        port(&mut graph, 31, "3", "out", "FL");
        // A microphone.
        add(&mut graph, 4, ObjectType::Node, &[("media.class", "Audio/Source"), ("node.name", "Firefox")]);
        port(&mut graph, 41, "4", "out", "FL");
        assert_eq!(links(&graph, "firefox"), [(21, 11), (22, 12)]);
        assert_eq!(links(&graph, "Doom"), []);
    }

    #[test]
    fn test_an_application_that_starts_again_is_heard_again() {
        let mut graph = listening();
        assert!(links(&graph, "Doom").is_empty());
        app(&mut graph, 2, "Doom");
        port(&mut graph, 21, "2", "out", "FL");
        assert_eq!(links(&graph, "Doom"), [(21, 11)]);
        graph.remove(21);
        graph.remove(2);
        assert!(links(&graph, "Doom").is_empty());
        app(&mut graph, 7, "Doom");
        port(&mut graph, 71, "7", "out", "FL");
        assert_eq!(links(&graph, "Doom"), [(71, 11)]);
    }

    /// Mono and the middle speaker are on both sides, or half of the
    /// recording is silent.
    #[test]
    fn test_every_channel_ends_up_on_its_side() {
        let mut graph = listening();
        app(&mut graph, 2, "Doom");
        for (id, channel) in [(21, "MONO"), (22, "FC"), (23, "RL"), (24, "SR")] {
            port(&mut graph, id, "2", "out", channel);
        }
        assert_eq!(links(&graph, "Doom"), [(21, 11), (21, 12), (22, 11), (22, 12), (23, 11), (24, 12)]);
    }

    /// Programs that talk to PipeWire directly name themselves only once, not
    /// on everything they play.
    #[test]
    fn test_an_application_can_be_known_by_its_connection() {
        let mut graph = listening();
        add(&mut graph, 5, ObjectType::Client, &[("application.name", "mpv")]);
        add(&mut graph, 2, ObjectType::Node, &[("media.class", "Stream/Output/Audio"), ("node.name", "x"), ("client.id", "5")]);
        port(&mut graph, 21, "2", "out", "FL");
        assert_eq!(links(&graph, "mpv"), [(21, 11)]);
    }

    #[test]
    fn test_samples_are_scaled_by_the_volume() {
        let bytes: Vec<u8> = [0.5f32, -0.25].iter().flat_map(|sample| sample.to_le_bytes()).collect();
        assert_eq!(samples(&bytes, 0.5), [0.25, -0.125]);
    }
}
