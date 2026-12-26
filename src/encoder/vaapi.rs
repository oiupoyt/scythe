//! Video encoding on Linux, with VAAPI.

use super::dmabuf::Mappings;
use super::ffi::{AvFrame, BufferRef, Codec, Scaler, check};
use super::gpu::GpuConverter;
use super::{Layout, VideoOptions, configure};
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
    /// Colour conversion on the GPU. None converts on the CPU.
    gpu: Option<GpuConverter>,
    gpu_failures: u32,
    /// Colour conversion on the CPU, set up when first needed.
    cpu: Option<Scaler>,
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

        let gpu = if std::env::var_os(CPU_CONVERSION_ENV).is_some() {
            Err(format!("{} is set", CPU_CONVERSION_ENV))
        } else {
            GpuConverter::new(&device, options.width, options.height, options.fps, options.full_range)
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
            gpu,
            gpu_failures: 0,
            cpu: None,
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

    pub fn encode_frame(&mut self, frame: &Frame, pts: i64) -> Result<Vec<Packet>, String> {
        let surface = match frame {
            Frame::Raw { width, height, stride, data } => {
                Layout { width: *width, height: *height, stride: *stride as usize, len: data.len() }
                    .check(self.options.width, self.options.height)?;
                unsafe { self.convert(data.as_ptr(), *stride as i32)? }
            }
            Frame::DmaBuf(buffer) => self.convert_dmabuf(buffer)?,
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

    fn convert_dmabuf(&mut self, buffer: &DmaBuf) -> Result<AvFrame, String> {
        let layout = Layout {
            width: buffer.width,
            height: buffer.height,
            stride: buffer.stride as usize,
            len: buffer.len() - buffer.offset as usize,
        };
        layout.check(self.options.width, self.options.height)?;

        if self.refused_dmabufs < MAX_GPU_FAILURES
            && let Some(gpu) = &mut self.gpu
        {
            match gpu.convert_dmabuf(buffer) {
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
        unsafe { self.convert(pixels, buffer.stride as i32) }
    }

    /// Converts a BGRX image to a surface the encoder takes: on the GPU when
    /// the driver allows, otherwise with swscale.
    ///
    /// # Safety
    /// `pixels` must point to `stride` readable bytes for every row.
    unsafe fn convert(&mut self, pixels: *const u8, stride: i32) -> Result<AvFrame, String> {
        if let Some(gpu) = &mut self.gpu {
            match unsafe { gpu.convert(pixels, stride) } {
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
                    }
                }
            }
        }
        let VideoOptions { width, height, full_range, .. } = self.options;
        let scaler = match &mut self.cpu {
            Some(scaler) => scaler,
            none => none.insert(Scaler::new(AVPixelFormat::AV_PIX_FMT_NV12, width, height, full_range)?),
        };
        let image = unsafe { scaler.convert(pixels, stride)? };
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
        assert!(encoder.encode_cached_frame(0).is_err(), "repeated a frame that does not exist");
        assert!(encoder.encode_frame(&grey(1280, 720), 0).is_err(), "took a frame of another size");
        let (start, frames) = (std::time::Instant::now(), 60);
        let mut packets = encoder.encode_frame(&grey(1920, 1080), 0).unwrap();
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
