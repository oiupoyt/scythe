//! Converting captured frames to the encoder's format on the GPU.

use super::ffi::{AvFrame, BufferRef, check};
use crate::capture::DmaBuf;
use ffmpeg_next::ffi::*;
use std::os::fd::AsRawFd;
use std::ptr;

/// Options for the scale_vaapi filter that converts BGRX frames to the
/// encoder's NV12 on the GPU, matching what the swscale path produces.
fn filter_args(full_range: bool) -> String {
    format!("format=nv12:out_range={}:out_color_matrix=bt709", if full_range { "full" } else { "limited" })
}

struct Graph(*mut AVFilterGraph);

impl Drop for Graph {
    fn drop(&mut self) {
        unsafe { avfilter_graph_free(&mut self.0) };
    }
}

/// Converts BGRX frames to NV12 with scale_vaapi. This replaces a swscale
/// pass on the CPU for every frame.
pub(super) struct GpuConverter {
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
    pub(super) fn new(device: &BufferRef, width: u32, height: u32, fps: u32, full_range: bool) -> Result<Self, String> {
        unsafe {
            let uploads = BufferRef::surface_pool(device, AVPixelFormat::AV_PIX_FMT_BGR0, width, height, 4)?;
            let mut pixels = AvFrame::new()?;
            let raw = pixels.get();
            raw.format = AVPixelFormat::AV_PIX_FMT_BGR0 as i32;
            raw.width = width as i32;
            raw.height = height as i32;

            let graph = Graph(avfilter_graph_alloc());
            let buffer = avfilter_get_by_name(c"buffer".as_ptr());
            let scale = avfilter_get_by_name(c"scale_vaapi".as_ptr());
            let buffersink = avfilter_get_by_name(c"buffersink".as_ptr());
            if graph.0.is_null() || buffer.is_null() || scale.is_null() || buffersink.is_null() {
                return Err("FFmpeg was built without scale_vaapi".into());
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

            let args = std::ffi::CString::new(filter_args(full_range)).map_err(|e| e.to_string())?;
            let (mut convert, mut sink) = (ptr::null_mut(), ptr::null_mut());
            let add = |filter: &mut *mut AVFilterContext, kind, name: &std::ffi::CStr, args| {
                avfilter_graph_create_filter(filter, kind, name.as_ptr(), args, ptr::null_mut(), graph.0)
            };
            check(add(&mut convert, scale, c"csc", args.as_ptr()), "could not create scale_vaapi")?;
            check(add(&mut sink, buffersink, c"out", ptr::null()), "could not create the buffer sink")?;
            check(avfilter_link(source, 0, convert, 0), "could not link the filters")?;
            check(avfilter_link(convert, 0, sink, 0), "could not link the filters")?;
            check(avfilter_graph_config(graph.0, ptr::null_mut()), "scale_vaapi cannot convert BGRX to NV12 on this driver")?;
            if av_buffersink_get_hw_frames_ctx(sink).is_null() {
                return Err("scale_vaapi produced no hardware frames".into());
            }
            Ok(Self { source, sink, _graph: graph, uploads, pixels })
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

    /// The GPU conversion has to produce what the swscale path produces:
    /// NV12, BT.709 coefficients, and the range the user picked.
    #[test]
    fn test_gpu_conversion_matches_the_software_path() {
        assert_eq!(filter_args(false), "format=nv12:out_range=limited:out_color_matrix=bt709");
        assert_eq!(filter_args(true), "format=nv12:out_range=full:out_color_matrix=bt709");
    }
}
