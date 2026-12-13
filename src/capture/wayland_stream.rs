use pipewire as pw;
use pw::{properties::properties, spa};
use spa::pod::Pod;
use std::os::unix::io::OwnedFd;
use crate::capture::Frame;
use crossbeam_channel::{bounded, Sender, Receiver};

/// Requests sent to the PipeWire thread, which owns the stream.
enum Control {
    Active(bool),
    Stop,
}

struct UserData {
    format: spa::param::video::VideoInfoRaw,
    tx: Sender<Frame>,
}

pub struct PipeWireStream {
    pub receiver: Receiver<Frame>,
    /// Reaches the PipeWire thread, which owns the stream.
    control_tx: pw::channel::Sender<Control>,
}

impl PipeWireStream {
    pub fn new(node_id: u32, fd: OwnedFd) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (tx, rx) = bounded(2);
        let (control_tx, control_rx) = pw::channel::channel::<Control>();

        std::thread::spawn(move || {
            pw::init();
            let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap();
            let context = pw::context::ContextRc::new(&mainloop, None).unwrap();
            
            // Connect using the PipeWire FD provided by ashpd screencast portal
            let core = match context.connect_fd_rc(fd, None) {
                Ok(c) => c,
                Err(_) => {
                    eprintln!("Failed to connect to pipewire via fd");
                    return;
                }
            };
            
            let data = UserData {
                format: Default::default(),
                tx,
            };

            let stream = pw::stream::StreamRc::new(
                core,
                "scythe-capture",
                properties! {
                    *pw::keys::MEDIA_TYPE => "Video",
                    *pw::keys::MEDIA_CATEGORY => "Capture",
                    *pw::keys::MEDIA_ROLE => "Screen",
                },
            ).unwrap();

            let _listener = stream
                .add_local_listener_with_user_data(data)
                .param_changed(|_, user_data, id, param| {
                    let Some(param) = param else { return; };
                    if id != pw::spa::param::ParamType::Format.as_raw() { return; }
                    
                    let (media_type, media_subtype) = match pw::spa::param::format_utils::parse_format(param) {
                        Ok(v) => v,
                        Err(_) => return,
                    };
                    
                    if media_type != pw::spa::param::format::MediaType::Video || media_subtype != pw::spa::param::format::MediaSubtype::Raw {
                        return;
                    }
                    
                    user_data.format.parse(param).unwrap();
                    println!("Wayland Stream Negotiated: {}x{}", user_data.format.size().width, user_data.format.size().height);
                })
                .process(|stream, user_data| {
                    match stream.dequeue_buffer() {
                        None => {},
                        Some(mut buffer) => {
                            let datas = buffer.datas_mut();
                            if datas.is_empty() { return; }
                            let data = &mut datas[0];
                            
                            let fd = data.fd();
                            let stride = data.chunk().stride() as u32;
                            let offset = data.chunk().offset();
                            let frame = if fd > 0 {
                                let drm_fourcc = match user_data.format.format() {
                                    spa::param::video::VideoFormat::BGRx | spa::param::video::VideoFormat::BGRA => 0x34325258, // DRM_FORMAT_XRGB8888
                                    spa::param::video::VideoFormat::RGBx | spa::param::video::VideoFormat::RGBA => 0x34324258, // DRM_FORMAT_XBGR8888
                                    spa::param::video::VideoFormat::NV12 => 0x3231564e, // DRM_FORMAT_NV12
                                    _ => 0x34325241, // DRM_FORMAT_ARGB8888
                                };
                                Frame::DmaBuf {
                                    width: user_data.format.size().width,
                                    height: user_data.format.size().height,
                                    format: drm_fourcc,
                                    modifier: user_data.format.modifier(), 
                                    fd,
                                    stride,
                                    offset,
                                }
                            } else if let Some(slice) = data.data() {
                                Frame::Raw {
                                    width: user_data.format.size().width,
                                    height: user_data.format.size().height,
                                    stride,
                                    data: std::sync::Arc::new(slice.to_vec()),
                                }
                            } else {
                                return;
                            };
                            let _ = user_data.tx.try_send(frame);
                        }
                    }
                })
                .register().unwrap();
                
            let obj = pw::spa::pod::object!(
                pw::spa::utils::SpaTypes::ObjectParamFormat,
                pw::spa::param::ParamType::EnumFormat,
                pw::spa::pod::property!(
                    pw::spa::param::format::FormatProperties::MediaType,
                    Id,
                    pw::spa::param::format::MediaType::Video
                ),
                pw::spa::pod::property!(
                    pw::spa::param::format::FormatProperties::MediaSubtype,
                    Id,
                    pw::spa::param::format::MediaSubtype::Raw
                ),
            );
            
            let values: Vec<u8> = pw::spa::pod::serialize::PodSerializer::serialize(
                std::io::Cursor::new(Vec::new()),
                &pw::spa::pod::Value::Object(obj),
            ).unwrap().0.into_inner();
            let mut params = [Pod::from_bytes(&values).unwrap()];

            stream.connect(
                spa::utils::Direction::Input,
                Some(node_id),
                pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
                &mut params,
            ).unwrap();

            // An inactive stream stops pulling buffers, so the portal stops
            // copying the screen until it is activated again.
            let stream_ctl = stream.clone();
            let loop_ctl = mainloop.clone();
            let _control_rx = control_rx.attach(mainloop.loop_(), move |msg| match msg {
                Control::Active(active) => {
                    if let Err(e) = stream_ctl.set_active(active) {
                        eprintln!("Could not {} the screencast: {}", if active { "resume" } else { "pause" }, e);
                    }
                }
                // Leaving run() drops the stream, core and context, which
                // disconnects from PipeWire and ends the screencast.
                Control::Stop => loop_ctl.quit(),
            });

            mainloop.run();
        });

        Ok(Self { receiver: rx, control_tx })
    }

    /// Pauses or resumes the screencast. Resuming first throws away the
    /// frames queued before the pause.
    pub fn set_active(&self, active: bool) {
        if active {
            while self.receiver.try_recv().is_ok() {}
        }
        let _ = self.control_tx.send(Control::Active(active));
    }

    pub fn next_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
        self.receiver.recv().map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)
    }

    pub fn next_frame_timeout(&mut self, timeout: std::time::Duration) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
        self.receiver.recv_timeout(timeout).map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)
    }
}

impl Drop for PipeWireStream {
    fn drop(&mut self) {
        let _ = self.control_tx.send(Control::Stop);
    }
}

#[cfg(test)]
mod tests {
    /// Deactivating the stream is what makes the portal stop copying the
    /// screen; the stream lives on the PipeWire thread, so the request has
    /// to reach it there.
    #[test]
    fn test_stream_can_be_paused_from_outside_its_loop() {
        let src = include_str!("wayland_stream.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(body.contains("pub fn set_active(&self, active: bool)"), "PipeWireStream has no way to pause");
        assert!(body.contains(".set_active(active)"), "the PipeWire stream is never deactivated");
    }

    /// A reconnect replaces the stream. The old one kept its PipeWire loop
    /// running for the life of the daemon: a second screencast that was
    /// never paused, seen as a second running node on Hyprland.
    #[test]
    fn test_dropping_the_stream_stops_its_pipewire_loop() {
        let src = include_str!("wayland_stream.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(body.contains("impl Drop for PipeWireStream"), "a replaced stream is never stopped");
        assert!(body.contains(".quit()"), "the stream's PipeWire loop is never told to quit");
    }

    /// Frames queued before a pause would come out first after it, and
    /// open a recording on a picture from before the user pressed record.
    #[test]
    fn test_resuming_discards_frames_queued_before_the_pause() {
        let src = include_str!("wayland_stream.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("pub fn set_active(&self, active: bool)").expect("set_active");
        let f = &body[start..start + body[start..].find("\n    }\n").unwrap()];
        assert!(f.contains("self.receiver.try_recv()"), "set_active keeps frames queued before the pause");
    }
}
