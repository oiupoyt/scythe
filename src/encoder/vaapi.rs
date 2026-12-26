//! Video encoding on Linux, with VAAPI.

use super::dmabuf::Mappings;
use super::ffi::{AvFrame, BufferRef, Codec, Letterbox, Scaler, check};
use super::gpu::{GpuConverter, Shape};
use super::{Layout, VideoOptions, configure};
use crate::capture::target::{Rect, View};
use crate::capture::{DmaBuf, Frame};
use crate::ring::Packet;
use ffmpeg_next::ffi::*;
use std::ffi::{CStr, CString};
use std::ptr;

/// Set to any value to convert colour on the CPU with swscale, as before.
const CPU_CONVERSION_ENV: &str = "SCYTHE_CPU_CONVERSION";

/// Conversions on the GPU that may fail in a row before it is given up. One
/// alone can be a moment without a free surface.
const MAX_GPU_FAILURES: u32 = 30;

/// Every GPU, in the kernel's order. FFmpeg alone would stop at the first,
/// which on many laptops is an NVIDIA card that VAAPI cannot encode on.
fn render_nodes() -> Vec<CString> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|entry| CString::new(entry.path().into_os_string().into_encoded_bytes()).ok())
        .collect();
    nodes.sort();
    nodes
}

/// Ways to open an encoder: low power or not, and the rate control. New Intel
/// GPUs have only the low-power encoder, others only the full one, and not
/// every driver has every rate control.
fn variants(options: &VideoOptions) -> [(bool, &'static CStr); 4] {
    let (wanted, rate_control) = (options.low_power, if options.constant_bitrate { c"CBR" } else { c"VBR" });
    [(wanted, rate_control), (!wanted, rate_control), (wanted, c"auto"), (!wanted, c"auto")]
}

pub struct VaapiEncoder {
    codec: Codec,
    device: BufferRef,
    /// Colour conversion on the GPU, for the shape of the last frame.
    gpu: Option<GpuConverter>,
    /// False converts on the CPU from now on.
    gpu_allowed: bool,
    /// A shape the GPU could not be set up for. Frames of it are converted
    /// on the CPU, until the shape changes.
    gpu_refused: Option<Shape>,
    gpu_failures: u32,
    /// Colour conversion on the CPU, set up when first needed.
    cpu: Option<Scaler>,
    /// Bars around pictures the GPU scaled, set up when first needed.
    letterbox: Option<Letterbox>,
    /// Where images converted on the CPU are uploaded to.
    uploads: BufferRef,
    /// The surface encoded last. An unchanged screen sends it again without
    /// another upload.
    last: Option<AvFrame>,
    /// Screen buffers in a row that the driver did not take directly.
    refused_dmabufs: u32,
    mappings: Mappings,
    force_keyframe: bool,
    options: VideoOptions,
}

impl VaapiEncoder {
    /// Opens an encoder on the first GPU that has it.
    pub(super) fn open(name: &CStr, options: &VideoOptions) -> Result<Self, String> {
        let found = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        if found.is_null() {
            return Err("not in this FFmpeg".into());
        }
        for soname in [c"libva.so.2", c"libva-drm.so.2", c"libdrm.so.2"] {
            crate::platform::library(soname)?;
        }
        let mut why = "no GPU".to_string();
        for node in render_nodes() {
            match Self::open_on(&node, found, options) {
                Ok(encoder) => return Ok(encoder),
                Err(e) => why = format!("{}: {}", node.to_string_lossy(), e),
            }
        }
        Err(why)
    }

    fn open_on(node: &CStr, found: *const AVCodec, options: &VideoOptions) -> Result<Self, String> {
        let mut device = ptr::null_mut();
        let created = unsafe { av_hwdevice_ctx_create(&mut device, AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI, node.as_ptr(), ptr::null_mut(), 0) };
        check(created, "no VAAPI driver")?;
        let device = BufferRef::take(device, "no VAAPI driver")?;
        let uploads = BufferRef::surface_pool(&device, AVPixelFormat::AV_PIX_FMT_NV12, options.width, options.height, 20)?;

        let canvas = (options.width, options.height);
        let gpu_allowed = std::env::var_os(CPU_CONVERSION_ENV).is_none();
        let gpu = if gpu_allowed {
            let shape = Shape { input: canvas, view: View::whole(canvas.0, canvas.1), canvas };
            GpuConverter::new(&device, shape, options.fps, options.full_range)
        } else {
            Err(format!("{} is set", CPU_CONVERSION_ENV))
        };
        let conversion = match &gpu {
            Ok(_) => "Colour conversion: GPU (scale_vaapi)".to_string(),
            Err(why) => format!("Colour conversion: CPU, because {}", why),
        };
        let gpu = gpu.ok();

        // The encoder takes the converter's surfaces when there is one.
        let surfaces = || gpu.as_ref().map_or_else(|| uploads.another(), GpuConverter::output_pool);
        let mut opened = Err(String::new());
        for (low_power, rate_control) in variants(options) {
            opened = Self::start(found, options, low_power, rate_control, surfaces());
            if opened.is_ok() {
                break;
            }
        }
        let codec = opened?;
        println!("{}", conversion);

        Ok(Self {
            codec,
            device,
            gpu_allowed: gpu.is_some(),
            gpu,
            gpu_refused: None,
            gpu_failures: 0,
            cpu: None,
            letterbox: None,
            uploads,
            last: None,
            refused_dmabufs: 0,
            mappings: Mappings::default(),
            force_keyframe: false,
            options: options.clone(),
        })
    }

    fn start(found: *const AVCodec, options: &VideoOptions, low_power: bool, rate_control: &CStr, surfaces: *mut AVBufferRef) -> Result<Codec, String> {
        let mut codec = Codec::new(found)?;
        configure(&mut codec, options);
        codec.get().pix_fmt = AVPixelFormat::AV_PIX_FMT_VAAPI;
        codec.get().hw_frames_ctx = surfaces;
        codec.option(c"rc_mode", rate_control);
        codec.option(c"async_depth", if options.low_power { c"2" } else { c"4" });
        if low_power {
            codec.option(c"low_power", c"1");
        }
        if options.low_power {
            codec.option(c"compression_level", c"1");
        }
        codec.open()?;
        Ok(codec)
    }

    pub fn force_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec.as_ptr()
    }

    /// Encodes the part of a frame the view names, in its place.
    pub fn encode_frame(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        let canvas = (self.options.width, self.options.height);
        let surface = match frame {
            Frame::Raw { width, height, stride, data } => {
                Layout { width: *width, height: *height, stride: *stride as usize, len: data.len() }.check(view, canvas)?;
                unsafe { self.convert(data.as_ptr(), *stride as i32, (*width, *height), view)? }
            }
            Frame::DmaBuf(buffer) => self.convert_dmabuf(buffer, view)?,
        };
        self.send(surface, pts)
    }

    /// Sends the last frame again, for a tick on which the screen did not
    /// change.
    pub fn encode_cached_frame(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        let surface = self.last.as_ref().ok_or("nothing has been encoded yet")?.share()?;
        self.send(surface, pts)
    }

    fn send(&mut self, mut surface: AvFrame, pts: i64) -> Result<Vec<Packet>, String> {
        surface.stamp(pts, self.force_keyframe);
        let mut packets = Vec::new();
        self.codec.encode(&surface, &mut packets)?;
        self.force_keyframe = false;
        self.last = Some(surface);
        Ok(packets)
    }

    /// Whether a picture leaves bars on the canvas.
    fn letterboxed(&self, view: &View) -> bool {
        view.place != Rect::sized(self.options.width, self.options.height)
    }

    /// The GPU converter for frames of this size and view. Built anew when
    /// they change, as for a window being resized. None converts on the CPU.
    /// A letterboxed picture comes out at its own size.
    fn gpu_for(&mut self, input: (u32, u32), view: &View) -> Option<&mut GpuConverter> {
        let output = (view.place.width, view.place.height);
        let view = View { area: view.area, place: Rect::sized(output.0, output.1) };
        let shape = Shape { input, view, canvas: output };
        if !self.gpu_allowed || self.gpu_refused == Some(shape) {
            return None;
        }
        if self.gpu.as_ref().is_none_or(|gpu| gpu.shape != shape) {
            // The old one goes first: its surfaces count against the GPU's memory.
            self.gpu = None;
            match GpuConverter::new(&self.device, shape, self.options.fps, self.options.full_range) {
                Ok(gpu) => {
                    self.gpu_refused = None;
                    self.gpu = Some(gpu);
                }
                Err(e) => {
                    println!("Converting {}x{} frames on the CPU, because {}", input.0, input.1, e);
                    self.gpu_refused = Some(shape);
                }
            }
        }
        self.gpu.as_mut()
    }

    fn convert_dmabuf(&mut self, buffer: &DmaBuf, view: &View) -> Result<AvFrame, String> {
        let layout = Layout {
            width: buffer.width,
            height: buffer.height,
            stride: buffer.stride as usize,
            len: buffer.len() - buffer.offset as usize,
        };
        layout.check(view, (self.options.width, self.options.height))?;

        if self.refused_dmabufs < MAX_GPU_FAILURES
            && let Some(gpu) = self.gpu_for((buffer.width, buffer.height), view)
        {
            match gpu.convert_dmabuf(buffer).and_then(|surface| self.place(surface, view)) {
                Ok(surface) => {
                    self.refused_dmabufs = 0;
                    return Ok(surface);
                }
                Err(e) => {
                    if self.refused_dmabufs == 0 {
                        println!("Screen buffers are copied through memory, because {}", e);
                    }
                    self.refused_dmabufs += 1;
                }
            }
        }
        let pixels = self.mappings.pixels(buffer)?;
        unsafe { self.convert(pixels, buffer.stride as i32, (buffer.width, buffer.height), view) }
    }

    /// Puts a surface the GPU converted in its place on the canvas: as it is
    /// when it fills the canvas, else between black bars painted on the CPU.
    fn place(&mut self, surface: AvFrame, view: &View) -> Result<AvFrame, String> {
        if !self.letterboxed(view) {
            return Ok(surface);
        }
        let mut picture = AvFrame::new()?;
        check(unsafe { av_hwframe_transfer_data(picture.as_ptr(), surface.as_ptr(), 0) }, "cannot read back the scaled picture")?;
        let VideoOptions { width, height, full_range, .. } = self.options;
        let letterbox = match &mut self.letterbox {
            Some(letterbox) => letterbox,
            none => none.insert(Letterbox::new(width, height, full_range)?),
        };
        let image = letterbox.place(&mut picture, view.place)?;
        let boxed = AvFrame::from_pool(&self.uploads)?;
        check(unsafe { av_hwframe_transfer_data(boxed.as_ptr(), image.as_ptr(), 0) }, "upload failed")?;
        Ok(boxed)
    }

    /// Converts the viewed part of a BGRX image to a surface the encoder
    /// takes: on the GPU when the driver allows, otherwise with swscale.
    ///
    /// # Safety
    /// `pixels` must point to `stride` readable bytes for every row of an
    /// image of `size`, and the view's area must lie inside it.
    unsafe fn convert(&mut self, pixels: *const u8, stride: i32, size: (u32, u32), view: &View) -> Result<AvFrame, String> {
        if let Some(gpu) = self.gpu_for(size, view) {
            match unsafe { gpu.convert(pixels, stride) }.and_then(|surface| self.place(surface, view)) {
                Ok(surface) => {
                    self.gpu_failures = 0;
                    return Ok(surface);
                }
                Err(e) => {
                    self.gpu_failures += 1;
                    if self.gpu_failures == 1 {
                        eprintln!("GPU colour conversion failed ({}); converting this frame on the CPU", e);
                    }
                    if self.gpu_failures >= MAX_GPU_FAILURES {
                        eprintln!("GPU colour conversion keeps failing; converting on the CPU from now on");
                        self.gpu = None;
                        self.gpu_allowed = false;
                    }
                }
            }
        }
        let VideoOptions { width, height, full_range, .. } = self.options;
        let scaler = match &mut self.cpu {
            Some(scaler) => scaler,
            none => none.insert(Scaler::new(AVPixelFormat::AV_PIX_FMT_NV12, width, height, full_range)?),
        };
        let image = unsafe { scaler.convert(pixels, stride, view)? };
        let surface = AvFrame::from_pool(&self.uploads)?;
        check(unsafe { av_hwframe_transfer_data(surface.as_ptr(), image.as_ptr(), 0) }, "upload failed")?;
        Ok(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ScytheConfig;

    fn grey(width: u32, height: u32) -> Frame {
        Frame::Raw { width, height, stride: width * 4, data: std::sync::Arc::new(vec![128; (width * height * 4) as usize]) }
    }

    /// Runs where there is a GPU, so not in CI.
    #[test]
    fn test_encoding_on_the_gpu() {
        let options = VideoOptions::from_config(&ScytheConfig::default(), (1920, 1080));
        let Ok(mut encoder) = VaapiEncoder::open(c"h264_vaapi", &options) else {
            eprintln!("skipped: no VAAPI");
            return;
        };
        let whole = View::whole(1920, 1080);
        assert!(encoder.encode_cached_frame(0).is_err(), "repeated a frame that does not exist");
        assert!(encoder.encode_frame(&grey(1280, 720), &whole, 0).is_err(), "took a frame of another size");
        let (start, frames) = (std::time::Instant::now(), 60);
        let mut packets = encoder.encode_frame(&grey(1920, 1080), &whole, 0).unwrap();
        for pts in 1..frames {
            packets.extend(encoder.encode_cached_frame(pts).unwrap());
        }
        let average = start.elapsed() / frames as u32;
        assert!(packets[0].is_keyframe());
        assert!(packets.len() >= 50, "{} packets from {} frames", packets.len(), frames);
        assert!(average.as_millis() < 35, "{:?} per frame", average);
    }

    /// Intel Arc and Core Ultra GPUs refused to open: they have only the
    /// low-power encoder, and it was tried only when the setting was on.
    #[test]
    fn test_both_entry_points_are_tried() {
        for low_power in [false, true] {
            let options = VideoOptions { low_power, ..VideoOptions::from_config(&ScytheConfig::default(), (1920, 1080)) };
            let variants = variants(&options);
            assert_eq!(variants[0], (low_power, c"CBR"), "the setting comes first");
            assert_eq!(variants[1], (!low_power, c"CBR"));
        }
    }
}
