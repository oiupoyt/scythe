//! Converting captured frames to the encoder's format on the GPU.

use super::ffi::{AvFrame, BufferRef, check};
use crate::capture::DmaBuf;
use crate::capture::target::{Rect, View};
use ffmpeg_next::ffi::*;
use std::ffi::{CStr, CString};
use std::os::fd::AsRawFd;
use std::ptr;

/// What a converter is built for: the size of the frames it takes, and the
/// view of them it encodes on a canvas of a given size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) input: (u32, u32),
    pub(super) view: View,
    pub(super) canvas: (u32, u32),
}

/// The filters after the source, with their options. scale_vaapi converts
/// BGRX to the encoder's NV12 the way the swscale path does: BT.709, in the
/// range the user picked. A crop only marks the frame; scale_vaapi reads
/// just that part. pad_vaapi puts black bars around a letterboxed picture.
fn filters(shape: &Shape, full_range: bool) -> Vec<(&'static CStr, String)> {
    let View { area, place } = shape.view;
    let mut chain = Vec::new();
    if area != Rect::sized(shape.input.0, shape.input.1) {
        chain.push((c"crop", format!("w={}:h={}:x={}:y={}:exact=1", area.width, area.height, area.x, area.y)));
    }
    let range = if full_range { "full" } else { "limited" };
    chain.push((c"scale_vaapi", format!("w={}:h={}:format=nv12:out_range={}:out_color_matrix=bt709", place.width, place.height, range)));
    if place != Rect::sized(shape.canvas.0, shape.canvas.1) {
        chain.push((c"pad_vaapi", format!("w={}:h={}:x={}:y={}:color=black", shape.canvas.0, shape.canvas.1, place.x, place.y)));
    }
    chain
}

struct Graph(*mut AVFilterGraph);

impl Drop for Graph {
    fn drop(&mut self) {
        unsafe { avfilter_graph_free(&mut self.0) };
    }
}

/// Converts BGRX frames to NV12 with scale_vaapi, cropping and letterboxing
/// on the way. This replaces a swscale pass on the CPU for every frame.
pub(super) struct GpuConverter {
    pub(super) shape: Shape,
    /// Owned by the graph.
    source: *mut AVFilterContext,
    /// Owned by the graph.
    sink: *mut AVFilterContext,
    _graph: Graph,
    /// Where frames are uploaded to.
    uploads: BufferRef,
    /// Describes pixels in memory for an upload; owns none.
    pixels: AvFrame,
}

impl GpuConverter {
    pub(super) fn new(device: &BufferRef, shape: Shape, fps: u32, full_range: bool) -> Result<Self, String> {
        let (width, height) = shape.input;
        unsafe {
            let uploads = BufferRef::surface_pool(device, AVPixelFormat::AV_PIX_FMT_BGR0, width, height, 4)?;
            let mut pixels = AvFrame::new()?;
            let raw = pixels.get();
            raw.format = AVPixelFormat::AV_PIX_FMT_BGR0 as i32;
            raw.width = width as i32;
            raw.height = height as i32;

            let graph = Graph(avfilter_graph_alloc());
            let buffer = avfilter_get_by_name(c"buffer".as_ptr());
            let buffersink = avfilter_get_by_name(c"buffersink".as_ptr());
            if graph.0.is_null() || buffer.is_null() || buffersink.is_null() {
                return Err("FFmpeg was built without filters".into());
            }

            let source = avfilter_graph_alloc_filter(graph.0, buffer, c"in".as_ptr());
            let params = av_buffersrc_parameters_alloc();
            if source.is_null() || params.is_null() {
                av_free(params as *mut libc::c_void);
                return Err("could not create the buffer source".into());
            }
            (*params).format = AVPixelFormat::AV_PIX_FMT_VAAPI as i32;
            (*params).width = width as i32;
            (*params).height = height as i32;
            (*params).time_base = AVRational { num: 1, den: fps as i32 };
            (*params).sample_aspect_ratio = AVRational { num: 1, den: 1 };
            (*params).hw_frames_ctx = uploads.as_ptr();
            let set = av_buffersrc_parameters_set(source, params);
            av_free(params as *mut libc::c_void);
            check(set, "could not set up the buffer source")?;
            check(avfilter_init_str(source, ptr::null()), "could not set up the buffer source")?;

            let mut last = source;
            for (index, (name, args)) in filters(&shape, full_range).into_iter().enumerate() {
                let kind = avfilter_get_by_name(name.as_ptr());
                if kind.is_null() {
                    return Err(format!("FFmpeg was built without {}", name.to_string_lossy()));
                }
                let args = CString::new(args).map_err(|e| e.to_string())?;
                let label = CString::new(format!("f{}", index)).map_err(|e| e.to_string())?;
                let mut filter = ptr::null_mut();
                let created = avfilter_graph_create_filter(&mut filter, kind, label.as_ptr(), args.as_ptr(), ptr::null_mut(), graph.0);
                check(created, &format!("could not create {}", name.to_string_lossy()))?;
                check(avfilter_link(last, 0, filter, 0), "could not link the filters")?;
                last = filter;
            }
            let mut sink = ptr::null_mut();
            let created = avfilter_graph_create_filter(&mut sink, buffersink, c"out".as_ptr(), ptr::null(), ptr::null_mut(), graph.0);
            check(created, "could not create the buffer sink")?;
            check(avfilter_link(last, 0, sink, 0), "could not link the filters")?;
            check(avfilter_graph_config(graph.0, ptr::null_mut()), "the GPU cannot convert this picture with this driver")?;
            if av_buffersink_get_hw_frames_ctx(sink).is_null() {
                return Err("scale_vaapi produced no hardware frames".into());
            }
            Ok(Self { shape, source, sink, _graph: graph, uploads, pixels })
        }
    }

    /// A reference to the pool the converted surfaces come from, for the
    /// encoder to own.
    pub(super) fn output_pool(&self) -> *mut AVBufferRef {
        unsafe { av_buffer_ref(av_buffersink_get_hw_frames_ctx(self.sink)) }
    }

    /// Uploads and converts one BGRX image.
    ///
    /// # Safety
    /// `pixels` must point to `stride` readable bytes for every row.
    pub(super) unsafe fn convert(&mut self, pixels: *const u8, stride: i32) -> Result<AvFrame, String> {
        let upload = AvFrame::from_pool(&self.uploads)?;
        let raw = self.pixels.get();
        raw.data[0] = pixels as *mut u8;
        raw.linesize[0] = stride;
        let uploaded = unsafe { av_hwframe_transfer_data(upload.as_ptr(), self.pixels.as_ptr(), 0) };
        self.pixels.get().data[0] = ptr::null_mut();
        check(uploaded, "upload failed")?;
        self.convert_surface(&upload)
    }

    /// Converts a screen buffer without copying it first. Not every driver
    /// can take buffers from the compositor.
    pub(super) fn convert_dmabuf(&mut self, buffer: &DmaBuf) -> Result<AvFrame, String> {
        let surface = unsafe { self.import(buffer)? };
        self.convert_surface(&surface)
    }

    unsafe fn import(&self, buffer: &DmaBuf) -> Result<AvFrame, String> {
        unsafe {
            let mut frame = AvFrame::new()?;
            let descriptor = av_mallocz(std::mem::size_of::<AVDRMFrameDescriptor>()) as *mut AVDRMFrameDescriptor;
            if descriptor.is_null() {
                return Err("out of memory".into());
            }
            let raw = frame.get();
            // Frees the descriptor with the frame.
            raw.buf[0] = av_buffer_create(descriptor as *mut u8, std::mem::size_of::<AVDRMFrameDescriptor>(), None, ptr::null_mut(), 0);
            if raw.buf[0].is_null() {
                av_free(descriptor as *mut libc::c_void);
                return Err("out of memory".into());
            }
            raw.data[0] = descriptor as *mut u8;
            raw.format = AVPixelFormat::AV_PIX_FMT_DRM_PRIME as i32;
            raw.width = buffer.width as i32;
            raw.height = buffer.height as i32;

            let descriptor = &mut *descriptor;
            descriptor.nb_objects = 1;
            descriptor.objects[0].fd = buffer.fd.as_raw_fd();
            descriptor.objects[0].size = buffer.len();
            descriptor.objects[0].format_modifier = buffer.modifier;
            descriptor.nb_layers = 1;
            descriptor.layers[0].format = buffer.format;
            descriptor.layers[0].nb_planes = 1;
            descriptor.layers[0].planes[0].offset = buffer.offset as isize;
            descriptor.layers[0].planes[0].pitch = buffer.stride as isize;

            let mut surface = AvFrame::new()?;
            surface.get().format = AVPixelFormat::AV_PIX_FMT_VAAPI as i32;
            surface.get().hw_frames_ctx = self.uploads.another();
            check(av_hwframe_map(surface.as_ptr(), frame.as_ptr(), 0), "the driver cannot take the screen buffer")?;
            Ok(surface)
        }
    }

    fn convert_surface(&mut self, surface: &AvFrame) -> Result<AvFrame, String> {
        unsafe {
            let keep = AV_BUFFERSRC_FLAG_KEEP_REF as i32;
            check(av_buffersrc_add_frame_flags(self.source, surface.as_ptr(), keep), "scale_vaapi refused the frame")?;
            let converted = AvFrame::new()?;
            check(av_buffersink_get_frame(self.sink, converted.as_ptr()), "scale_vaapi returned no frame")?;
            Ok(converted)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(shape: &Shape) -> Vec<String> {
        filters(shape, false).into_iter().map(|(name, args)| format!("{} {}", name.to_string_lossy(), args)).collect()
    }

    /// The GPU conversion has to produce what the swscale path produces:
    /// NV12, BT.709 coefficients, and the range the user picked.
    #[test]
    fn test_gpu_conversion_matches_the_software_path() {
        let screen = Shape { input: (1920, 1080), view: View::whole(1920, 1080), canvas: (1920, 1080) };
        assert_eq!(names(&screen), ["scale_vaapi w=1920:h=1080:format=nv12:out_range=limited:out_color_matrix=bt709"]);
        assert!(filters(&screen, true)[0].1.contains("out_range=full"));
    }

    #[test]
    fn test_a_region_is_cropped_before_it_is_converted() {
        let view = View { area: Rect::new(100, 50, 800, 600), place: Rect::sized(800, 600) };
        let region = Shape { input: (1920, 1080), view, canvas: (800, 600) };
        assert_eq!(
            names(&region),
            ["crop w=800:h=600:x=100:y=50:exact=1", "scale_vaapi w=800:h=600:format=nv12:out_range=limited:out_color_matrix=bt709"]
        );
    }

    #[test]
    fn test_a_resized_window_is_scaled_and_letterboxed() {
        let view = View { area: Rect::sized(640, 720), place: Rect::new(320, 0, 640, 720) };
        let window = Shape { input: (640, 720), view, canvas: (1280, 720) };
        assert_eq!(
            names(&window),
            [
                "scale_vaapi w=640:h=720:format=nv12:out_range=limited:out_color_matrix=bt709",
                "pad_vaapi w=1280:h=720:x=320:y=0:color=black"
            ]
        );
    }
}
