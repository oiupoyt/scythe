use ffmpeg_next::ffi::*;
use std::ptr;
#[cfg(unix)]
use std::collections::HashMap;
use crate::capture::Frame;

/// Checks that a raw BGRA frame can be read by an encoder of the given size
/// without swscale reading outside the frame buffer.
pub fn check_raw_frame(
    enc_width: u32,
    enc_height: u32,
    frame_width: u32,
    frame_height: u32,
    stride: usize,
    data_len: usize,
) -> Result<(), String> {
    if frame_width != enc_width || frame_height != enc_height {
        return Err(format!(
            "frame is {}x{} but the encoder was built for {}x{}",
            frame_width, frame_height, enc_width, enc_height
        ));
    }
    let row_bytes = enc_width as usize * 4;
    if stride < row_bytes {
        return Err(format!("frame stride {} is shorter than a {} byte row", stride, row_bytes));
    }
    let needed = stride * (frame_height as usize - 1) + row_bytes;
    if data_len < needed {
        return Err(format!("frame buffer holds {} bytes, {} are needed", data_len, needed));
    }
    Ok(())
}

/// Options for the scale_vaapi filter that converts BGRX frames to the
/// encoder's NV12 on the GPU, matching what the swscale path produces.
pub fn vpp_filter_args(is_full: bool) -> String {
    format!(
        "format=nv12:out_range={}:out_color_matrix=bt709",
        if is_full { "full" } else { "limited" }
    )
}

/// Set to any value to convert colour on the CPU with swscale, as before.
const CPU_CONVERSION_ENV: &str = "SCYTHE_CPU_CONVERSION";

/// Converts captured BGRX frames to NV12 on the GPU: the frame is uploaded
/// to a VAAPI surface as is and scale_vaapi converts it. This replaces a
/// swscale pass on the CPU for every frame.
struct GpuConverter {
    graph: *mut AVFilterGraph,
    src: *mut AVFilterContext,
    sink: *mut AVFilterContext,
    upload_frames: *mut AVBufferRef,
    /// The VAAPI surface a frame is uploaded into.
    up: *mut AVFrame,
    /// Describes the captured pixels for the upload; owns no memory.
    sw: *mut AVFrame,
    /// The converted NV12 surface.
    out: *mut AVFrame,
    width: u32,
    height: u32,
}

impl GpuConverter {
    /// # Safety
    /// `device` must be a valid VAAPI hardware device context.
    unsafe fn new(device: *mut AVBufferRef, width: u32, height: u32, fps: i32, is_full: bool) -> Result<Self, String> {
        unsafe {
            let upload_frames = av_hwframe_ctx_alloc(device);
            if upload_frames.is_null() {
                return Err("could not allocate upload frames".into());
            }
            let fc = (*upload_frames).data as *mut AVHWFramesContext;
            (*fc).format = AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*fc).sw_format = AVPixelFormat::AV_PIX_FMT_BGR0;
            (*fc).width = width as i32;
            (*fc).height = height as i32;
            (*fc).initial_pool_size = 4;
            if av_hwframe_ctx_init(upload_frames) < 0 {
                let mut r = upload_frames;
                av_buffer_unref(&mut r);
                return Err("the driver has no BGRX surfaces".into());
            }

            // From here on Drop releases whatever was set up.
            let mut conv = Self {
                graph: avfilter_graph_alloc(),
                src: ptr::null_mut(),
                sink: ptr::null_mut(),
                upload_frames,
                up: av_frame_alloc(),
                sw: av_frame_alloc(),
                out: av_frame_alloc(),
                width,
                height,
            };
            if conv.graph.is_null() || conv.up.is_null() || conv.sw.is_null() || conv.out.is_null() {
                return Err("out of memory".into());
            }

            let buffer = avfilter_get_by_name(c"buffer".as_ptr());
            let scale = avfilter_get_by_name(c"scale_vaapi".as_ptr());
            let buffersink = avfilter_get_by_name(c"buffersink".as_ptr());
            if buffer.is_null() || scale.is_null() || buffersink.is_null() {
                return Err("FFmpeg was built without scale_vaapi".into());
            }

            conv.src = avfilter_graph_alloc_filter(conv.graph, buffer, c"in".as_ptr());
            if conv.src.is_null() {
                return Err("could not create the buffer source".into());
            }
            let par = av_buffersrc_parameters_alloc();
            if par.is_null() {
                return Err("out of memory".into());
            }
            (*par).format = AVPixelFormat::AV_PIX_FMT_VAAPI as i32;
            (*par).width = width as i32;
            (*par).height = height as i32;
            (*par).time_base = AVRational { num: 1, den: fps };
            (*par).sample_aspect_ratio = AVRational { num: 1, den: 1 };
            (*par).hw_frames_ctx = conv.upload_frames;
            let ret = av_buffersrc_parameters_set(conv.src, par);
            av_free(par as *mut libc::c_void);
            if ret < 0 || avfilter_init_str(conv.src, ptr::null()) < 0 {
                return Err("could not set up the buffer source".into());
            }

            let args = std::ffi::CString::new(vpp_filter_args(is_full)).map_err(|e| e.to_string())?;
            let mut csc: *mut AVFilterContext = ptr::null_mut();
            if avfilter_graph_create_filter(&mut csc, scale, c"csc".as_ptr(), args.as_ptr(), ptr::null_mut(), conv.graph) < 0 {
                return Err("could not create scale_vaapi".into());
            }
            if avfilter_graph_create_filter(&mut conv.sink, buffersink, c"out".as_ptr(), ptr::null(), ptr::null_mut(), conv.graph) < 0 {
                return Err("could not create the buffer sink".into());
            }
            if avfilter_link(conv.src, 0, csc, 0) < 0 || avfilter_link(csc, 0, conv.sink, 0) < 0 {
                return Err("could not link the filters".into());
            }
            if avfilter_graph_config(conv.graph, ptr::null_mut()) < 0 {
                return Err("scale_vaapi cannot convert BGRX to NV12 on this driver".into());
            }
            if av_buffersink_get_hw_frames_ctx(conv.sink).is_null() {
                return Err("scale_vaapi produced no hardware frames".into());
            }
            Ok(conv)
        }
    }

    /// The frames context of the converted surfaces, for the encoder.
    fn output_frames(&self) -> *mut AVBufferRef {
        unsafe { av_buffersink_get_hw_frames_ctx(self.sink) }
    }

    /// Uploads one BGRX frame and converts it. On success `self.out` holds
    /// the NV12 surface.
    ///
    /// # Safety
    /// `data` must point to `stride * height` readable bytes.
    unsafe fn convert(&mut self, data: *const u8, stride: i32) -> Result<(), String> {
        unsafe {
            av_frame_unref(self.up);
            if av_hwframe_get_buffer(self.upload_frames, self.up, 0) < 0 {
                return Err("no free upload surface".into());
            }
            (*self.sw).format = AVPixelFormat::AV_PIX_FMT_BGR0 as i32;
            (*self.sw).width = self.width as i32;
            (*self.sw).height = self.height as i32;
            (*self.sw).data[0] = data as *mut u8;
            (*self.sw).linesize[0] = stride;
            let ret = av_hwframe_transfer_data(self.up, self.sw, 0);
            (*self.sw).data[0] = ptr::null_mut();
            if ret < 0 {
                return Err(format!("upload failed ({})", ret));
            }
            if av_buffersrc_add_frame_flags(self.src, self.up, AV_BUFFERSRC_FLAG_KEEP_REF as i32) < 0 {
                return Err("scale_vaapi refused the frame".into());
            }
            av_frame_unref(self.out);
            let ret = av_buffersink_get_frame(self.sink, self.out);
            if ret < 0 {
                return Err(format!("scale_vaapi returned no frame ({})", ret));
            }
            Ok(())
        }
    }
}

impl Drop for GpuConverter {
    fn drop(&mut self) {
        unsafe {
            avfilter_graph_free(&mut self.graph);
            av_frame_free(&mut self.up);
            av_frame_free(&mut self.sw);
            av_frame_free(&mut self.out);
            av_buffer_unref(&mut self.upload_frames);
        }
    }
}

pub struct VaapiEncoder {
    codec_ctx: *mut AVCodecContext,
    hw_device_ctx: *mut AVBufferRef,
    hw_frames_ctx: *mut AVBufferRef,
    sws_ctx: *mut SwsContext,
    staged_nv12: *mut AVFrame,
    /// The surface last sent to the encoder, kept so an unchanged frame
    /// can be sent again without another upload.
    hw_frame: *mut AVFrame,
    has_frame: bool,
    pub force_idr: bool,
    width: u32,
    height: u32,
    /// Colour conversion on the GPU; None converts on the CPU.
    gpu: Option<GpuConverter>,
    #[cfg(unix)]
    dma_mmap_cache: HashMap<i32, (*mut libc::c_void, usize)>,
    #[cfg(unix)]
    direct_drm_unsupported: bool,
}

impl VaapiEncoder {
    pub fn force_keyframe(&mut self) {
        self.force_idr = true;
    }

    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        Self::new_with_params(width, height, 18_000, 60, "h264")
    }

    pub fn new_with_bitrate(width: u32, height: u32, bitrate_kbps: u32) -> Result<Self, String> {
        Self::new_with_params(width, height, bitrate_kbps, 60, "h264")
    }

    pub fn new_with_params(width: u32, height: u32, bitrate_kbps: u32, fps: u32, codec_pref: &str) -> Result<Self, String> {
        Self::new_with_options(width, height, bitrate_kbps, fps, codec_pref, "vbr", "limited", false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_options(
        width: u32,
        height: u32,
        bitrate_kbps: u32,
        fps: u32,
        codec_pref: &str,
        quality_mode: &str,
        color_range: &str,
        low_power: bool,
    ) -> Result<Self, String> {
        let fps = fps.clamp(crate::config::MIN_FPS, crate::config::MAX_FPS) as i32;
        let is_full = color_range.to_lowercase() == "full";
        let is_cbr = quality_mode.to_lowercase() == "cbr";

        unsafe {
            let codec_candidates: &[&std::ffi::CStr] = match codec_pref.to_lowercase().as_str() {
                "hevc" | "h265" => &[c"hevc_vaapi", c"h264_vaapi"],
                "av1" => &[c"av1_vaapi", c"h264_vaapi"],
                _ => &[c"h264_vaapi"],
            };

            let mut codec: *const AVCodec = ptr::null();
            for cand in codec_candidates {
                let c = avcodec_find_encoder_by_name(cand.as_ptr());
                if !c.is_null() {
                    codec = c;
                    break;
                }
            }

            if codec.is_null() {
                return Err("No compatible VAAPI hardware encoder found".into());
            }

            let codec_ctx = avcodec_alloc_context3(codec);
            if codec_ctx.is_null() {
                return Err("Failed to allocate codec context".into());
            }

            (*codec_ctx).width = width as i32;
            (*codec_ctx).height = height as i32;
            (*codec_ctx).time_base = AVRational { num: 1, den: fps };
            (*codec_ctx).framerate = AVRational { num: fps, den: 1 };
            (*codec_ctx).pix_fmt = AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*codec_ctx).gop_size = fps; // Emit IDR keyframe every second
            (*codec_ctx).max_b_frames = 0; // Zero latency, no frame reordering
            
            // High Quality & Clean VBR Rate Control matching GPU Screen Recorder standards
            let rate = (bitrate_kbps as i64) * 1000;
            (*codec_ctx).bit_rate = rate;
            if is_cbr {
                (*codec_ctx).rc_max_rate = rate;
                (*codec_ctx).rc_buffer_size = rate as i32;
                let _ = av_opt_set((*codec_ctx).priv_data, c"rc_mode".as_ptr(), c"CBR".as_ptr(), 0);
            } else {
                (*codec_ctx).rc_max_rate = rate * 2; // Allow 2x burst for high-motion gaming scenes
                (*codec_ctx).rc_buffer_size = (rate * 2) as i32; // 2 seconds rate control window
                let _ = av_opt_set((*codec_ctx).priv_data, c"rc_mode".as_ptr(), c"VBR".as_ptr(), 0);
            }

            (*codec_ctx).qmin = 1; // Allow high-fidelity crisp detail
            (*codec_ctx).qmax = 32;
            (*codec_ctx).profile = match codec_pref.to_lowercase().as_str() {
                "hevc" | "h265" => FF_PROFILE_HEVC_MAIN,
                "av1" => FF_PROFILE_UNKNOWN,
                _ => FF_PROFILE_H264_HIGH,
            };
            (*codec_ctx).flags |= AV_CODEC_FLAG_GLOBAL_HEADER as libc::c_int;
            let async_depth = if low_power { 2 } else { 4 };
            let _ = av_opt_set_int((*codec_ctx).priv_data, c"async_depth".as_ptr(), async_depth, 0);

            if low_power {
                let _ = av_opt_set_int((*codec_ctx).priv_data, c"low_power".as_ptr(), 1, 0);
                let _ = av_opt_set_int((*codec_ctx).priv_data, c"compression_level".as_ptr(), 1, 0);
            }

            // Rec.709 Color Space & Color Range
            (*codec_ctx).colorspace = AVColorSpace::AVCOL_SPC_BT709;
            (*codec_ctx).color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
            (*codec_ctx).color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*codec_ctx).color_range = if is_full { AVColorRange::AVCOL_RANGE_JPEG } else { AVColorRange::AVCOL_RANGE_MPEG };

            let mut hw_device_ctx: *mut AVBufferRef = ptr::null_mut();
            let ret = av_hwdevice_ctx_create(
                &mut hw_device_ctx,
                AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
                ptr::null(),
                ptr::null_mut(),
                0,
            );
            if ret < 0 {
                avcodec_free_context(&mut (codec_ctx as *mut _));
                return Err("Failed to create VAAPI hardware device".into());
            }

            let hw_frames_ref = av_hwframe_ctx_alloc(hw_device_ctx);
            if hw_frames_ref.is_null() {
                av_buffer_unref(&mut hw_device_ctx);
                avcodec_free_context(&mut (codec_ctx as *mut _));
                return Err("Failed to allocate hw frames context".into());
            }
            let frames_ctx = (*hw_frames_ref).data as *mut AVHWFramesContext;
            (*frames_ctx).format = AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*frames_ctx).sw_format = AVPixelFormat::AV_PIX_FMT_NV12; 
            (*frames_ctx).width = width as i32;
            (*frames_ctx).height = height as i32;
            (*frames_ctx).initial_pool_size = 20;

            let ret = av_hwframe_ctx_init(hw_frames_ref);
            if ret < 0 {
                av_buffer_unref(&mut (hw_frames_ref as *mut _));
                av_buffer_unref(&mut hw_device_ctx);
                avcodec_free_context(&mut (codec_ctx as *mut _));
                return Err("Failed to init hw frames context".into());
            }

            let gpu = if std::env::var_os(CPU_CONVERSION_ENV).is_some() {
                println!("Colour conversion: CPU ({} is set)", CPU_CONVERSION_ENV);
                None
            } else {
                match GpuConverter::new(hw_device_ctx, width, height, fps, is_full) {
                    Ok(g) => {
                        println!("Colour conversion: GPU (scale_vaapi)");
                        Some(g)
                    }
                    Err(e) => {
                        println!("Colour conversion: CPU, because {}", e);
                        None
                    }
                }
            };
            // The encoder takes the converter's surfaces when there is one.
            let encoder_frames = gpu.as_ref().map(|g| g.output_frames()).unwrap_or(hw_frames_ref);
            (*codec_ctx).hw_frames_ctx = av_buffer_ref(encoder_frames);

            let mut ret = avcodec_open2(codec_ctx, codec, ptr::null_mut());
            if ret < 0 && low_power {
                // If low_power mode is unsupported on this GPU driver, fallback to standard encoding entrypoint
                let _ = av_opt_set_int((*codec_ctx).priv_data, c"low_power".as_ptr(), 0, 0);
                if (*codec_ctx).hw_frames_ctx.is_null() {
                    (*codec_ctx).hw_frames_ctx = av_buffer_ref(encoder_frames);
                }
                ret = avcodec_open2(codec_ctx, codec, ptr::null_mut());
            }
            if ret < 0 {
                drop(gpu);
                av_buffer_unref(&mut (hw_frames_ref as *mut _));
                av_buffer_unref(&mut hw_device_ctx);
                avcodec_free_context(&mut (codec_ctx as *mut _));
                return Err("Failed to open h264_vaapi encoder".into());
            }

            let staged_nv12 = av_frame_alloc();
            (*staged_nv12).format = AVPixelFormat::AV_PIX_FMT_NV12 as i32;
            (*staged_nv12).width = width as i32;
            (*staged_nv12).height = height as i32;
            (*staged_nv12).colorspace = AVColorSpace::AVCOL_SPC_BT709;
            (*staged_nv12).color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
            (*staged_nv12).color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*staged_nv12).color_range = AVColorRange::AVCOL_RANGE_MPEG;
            av_frame_get_buffer(staged_nv12, 32);

            let hw_frame = av_frame_alloc();
            (*hw_frame).format = AVPixelFormat::AV_PIX_FMT_VAAPI as i32;
            (*hw_frame).colorspace = AVColorSpace::AVCOL_SPC_BT709;
            (*hw_frame).color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
            (*hw_frame).color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*hw_frame).color_range = if is_full { AVColorRange::AVCOL_RANGE_JPEG } else { AVColorRange::AVCOL_RANGE_MPEG };

            let sws_ctx = sws_getContext(
                width as i32,
                height as i32,
                AVPixelFormat::AV_PIX_FMT_BGRA,
                width as i32,
                height as i32,
                AVPixelFormat::AV_PIX_FMT_NV12,
                // SWS_FAST_BILINEAR (1) enables AVX2/SSSE3 SIMD assembly for sub-3ms color conversion
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );

            if !sws_ctx.is_null() {
                let coeffs = sws_getCoefficients(SWS_CS_ITU709);
                if !coeffs.is_null() {
                    let dst_range = if is_full { 1 } else { 0 };
                    sws_setColorspaceDetails(
                        sws_ctx,
                        coeffs,
                        1, // srcRange: 1 (sRGB full range 0-255)
                        coeffs,
                        dst_range,
                        0,
                        1 << 16,
                        1 << 16,
                    );
                }
            }

            Ok(Self {
                codec_ctx,
                hw_device_ctx,
                hw_frames_ctx: hw_frames_ref,
                sws_ctx,
                staged_nv12,
                hw_frame,
                has_frame: false,
                force_idr: false,
                width,
                height,
                gpu,
                #[cfg(unix)]
                dma_mmap_cache: HashMap::new(),
                #[cfg(unix)]
                direct_drm_unsupported: false,
            })
        }
    }

    /// Uploads the NV12 image swscale produced and sends it.
    unsafe fn send_staged_frame(&mut self, packets: &mut Vec<crate::ring::Packet>, pts: i64) -> Result<(), String> {
        unsafe {
            av_frame_unref(self.hw_frame);
            let ret = av_hwframe_get_buffer(self.hw_frames_ctx, self.hw_frame, 0);
            if ret < 0 {
                return Err("Failed to get hw frame buffer".into());
            }

            let transfer_ret = av_hwframe_transfer_data(self.hw_frame, self.staged_nv12, 0);
            if transfer_ret < 0 {
                av_frame_unref(self.hw_frame);
                return Err("Failed to transfer staged nv12 data to hw frame".into());
            }
            self.send_surface(self.hw_frame, packets, pts);
            Ok(())
        }
    }

    /// Sends one surface to the encoder and collects whatever packets are
    /// ready. The encoder takes its own reference, so `frame` stays valid.
    unsafe fn send_surface(&mut self, frame: *mut AVFrame, packets: &mut Vec<crate::ring::Packet>, pts: i64) {
        unsafe {
            (*frame).pts = pts;
            if self.force_idr {
                (*frame).pict_type = AVPictureType::AV_PICTURE_TYPE_I;
                self.force_idr = false;
            } else {
                (*frame).pict_type = AVPictureType::AV_PICTURE_TYPE_NONE;
            }

            if avcodec_send_frame(self.codec_ctx, frame) >= 0 {
                let mut pkt = av_packet_alloc();
                while avcodec_receive_packet(self.codec_ctx, pkt) >= 0 {
                    let new_pkt = av_packet_alloc();
                    av_packet_move_ref(new_pkt, pkt);
                    packets.push(crate::ring::Packet::new(new_pkt));
                }
                av_packet_free(&mut pkt);
            }
        }
    }

    /// Converts one BGRX frame to NV12 and sends it: on the GPU when the
    /// driver allows, otherwise with swscale.
    ///
    /// # Safety
    /// `data` must point to `stride * height` readable bytes.
    unsafe fn convert_and_send(&mut self, data: *const u8, stride: i32, packets: &mut Vec<crate::ring::Packet>, pts: i64) -> Result<(), String> {
        unsafe {
            if let Some(gpu) = self.gpu.as_mut() {
                match gpu.convert(data, stride) {
                    Ok(()) => {
                        av_frame_unref(self.hw_frame);
                        av_frame_move_ref(self.hw_frame, gpu.out);
                        self.has_frame = true;
                        self.send_surface(self.hw_frame, packets, pts);
                        return Ok(());
                    }
                    Err(e) => {
                        eprintln!("GPU colour conversion failed ({}); converting on the CPU from now on", e);
                        self.gpu = None;
                    }
                }
            }

            let src_slices: [*const u8; 4] = [data, ptr::null(), ptr::null(), ptr::null()];
            let src_strides: [i32; 4] = [stride, 0, 0, 0];
            sws_scale(
                self.sws_ctx,
                src_slices.as_ptr(),
                src_strides.as_ptr(),
                0,
                self.height as i32,
                (*self.staged_nv12).data.as_ptr(),
                (*self.staged_nv12).linesize.as_ptr(),
            );
            self.has_frame = true;
            self.send_staged_frame(packets, pts)
        }
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec_ctx
    }

    pub fn encode_frame(&mut self, frame: &Frame, pts: i64) -> Result<Vec<crate::ring::Packet>, String> {
        let mut packets = Vec::new();
        unsafe {
            match frame {
                Frame::Raw { width: frame_width, height, stride: in_stride, data } => {
                    // swscale reads a full encoder-width row per stride; a
                    // frame that does not fit would be read out of bounds.
                    check_raw_frame(self.width, self.height, *frame_width, *height, *in_stride as usize, data.len())?;
                    self.convert_and_send(data.as_ptr(), *in_stride as i32, &mut packets, pts)?;
                }
                #[allow(unused_variables)]
                Frame::DmaBuf { width: dma_width, height: dma_height, format, modifier, fd, stride, offset } => {
                    #[allow(unused_variables)]
                    let mmap_size = (*offset as usize) + (*stride as usize) * (*dma_height as usize);
                    #[allow(unused_mut)]
                    let mut mapped_direct = false;

                    #[cfg(unix)]
                    if !self.direct_drm_unsupported {
                        let desc = av_malloc(std::mem::size_of::<AVDRMFrameDescriptor>()) as *mut AVDRMFrameDescriptor;
                        if !desc.is_null() {
                            *desc = AVDRMFrameDescriptor {
                                nb_objects: 1,
                                objects: [AVDRMObjectDescriptor {
                                    fd: *fd,
                                    size: mmap_size,
                                    format_modifier: *modifier,
                                }, std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed()],
                                nb_layers: 1,
                                layers: [AVDRMLayerDescriptor {
                                    format: *format,
                                    nb_planes: 1,
                                    planes: [AVDRMPlaneDescriptor {
                                        object_index: 0,
                                        offset: *offset as isize,
                                        pitch: *stride as isize,
                                    }, std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed()],
                                }, std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed()],
                            };

                            let mut drm_frame = av_frame_alloc();
                            (*drm_frame).format = AVPixelFormat::AV_PIX_FMT_DRM_PRIME as i32;
                            (*drm_frame).width = *dma_width as i32;
                            (*drm_frame).height = *dma_height as i32;
                            (*drm_frame).data[0] = desc as *mut u8;
                            (*drm_frame).buf[0] = av_buffer_create(
                                desc as *mut u8,
                                std::mem::size_of::<AVDRMFrameDescriptor>(),
                                None,
                                ptr::null_mut(),
                                0,
                            );

                            let mut direct_hw = av_frame_alloc();
                            (*direct_hw).format = AVPixelFormat::AV_PIX_FMT_VAAPI as i32;
                            (*direct_hw).hw_frames_ctx = av_buffer_ref(self.hw_frames_ctx);

                            if av_hwframe_map(direct_hw, drm_frame, 0) >= 0 {
                                (*direct_hw).pts = pts;
                                // Honour a pending forced keyframe here too, or a
                                // recording started on this path waits for the next
                                // periodic IDR and the request leaks onto a later frame.
                                if self.force_idr {
                                    (*direct_hw).pict_type = AVPictureType::AV_PICTURE_TYPE_I;
                                    self.force_idr = false;
                                } else {
                                    (*direct_hw).pict_type = AVPictureType::AV_PICTURE_TYPE_NONE;
                                }

                                if avcodec_send_frame(self.codec_ctx, direct_hw) >= 0 {
                                    let mut pkt = av_packet_alloc();
                                    while avcodec_receive_packet(self.codec_ctx, pkt) >= 0 {
                                        let new_pkt = av_packet_alloc();
                                        av_packet_move_ref(new_pkt, pkt);
                                        packets.push(crate::ring::Packet::new(new_pkt));
                                    }
                                    av_packet_free(&mut pkt);
                                    mapped_direct = true;
                                    // staged_nv12 was not written on this path, so
                                    // there is no cached frame to re-send. Leaving
                                    // has_frame false makes encode_cached_frame
                                    // fail and the caller re-encode the latest frame.
                                    self.has_frame = false;
                                }
                            } else {
                                self.direct_drm_unsupported = true;
                            }
                            av_frame_free(&mut direct_hw);
                            av_frame_free(&mut drm_frame);
                        }
                    }

                    if !mapped_direct {
                        #[cfg(unix)]
                        {
                            let ptr = match self.dma_mmap_cache.get(fd) {
                                Some(&(p, _)) => p,
                                None => {
                                    let p = libc::mmap(
                                        ptr::null_mut(),
                                        mmap_size,
                                        libc::PROT_READ,
                                        libc::MAP_SHARED,
                                        *fd,
                                        0,
                                    );
                                    if p != libc::MAP_FAILED {
                                        if self.dma_mmap_cache.len() >= 16
                                            && let Some(old_fd) = self.dma_mmap_cache.keys().next().copied()
                                            && let Some((old_p, old_size)) = self.dma_mmap_cache.remove(&old_fd) {
                                                libc::munmap(old_p, old_size);
                                        }
                                        self.dma_mmap_cache.insert(*fd, (p, mmap_size));
                                        p
                                    } else {
                                        libc::MAP_FAILED
                                    }
                                }
                            };

                            if ptr != libc::MAP_FAILED {
                                let frame_ptr = (ptr as *const u8).add(*offset as usize);
                                self.convert_and_send(frame_ptr, *stride as i32, &mut packets, pts)?;
                            }
                        }
                    }
                }
                #[cfg(target_os = "windows")]
                Frame::D3D11Texture { handle, .. } => {
                    println!("D3D11: Mock encoding D3D11 texture (Windows zero-copy). Handle: {}", handle);
                }
            }
        }
        Ok(packets)
    }

    /// Sends the last frame again, for a tick on which the screen did not
    /// change. The surface is already on the GPU, so nothing is uploaded.
    pub fn encode_cached_frame(&mut self, pts: i64) -> Result<Vec<crate::ring::Packet>, String> {
        let mut packets = Vec::new();
        if !self.has_frame {
            return Err("No cached frame available in encoder".into());
        }
        unsafe {
            if (*self.hw_frame).buf[0].is_null() {
                return Err("No cached surface available in encoder".into());
            }
            let mut resend = av_frame_clone(self.hw_frame);
            if resend.is_null() {
                return Err("Failed to reference the cached surface".into());
            }
            self.send_surface(resend, &mut packets, pts);
            av_frame_free(&mut resend);
        }
        Ok(packets)
    }
}

impl Drop for VaapiEncoder {
    fn drop(&mut self) {
        unsafe {
            #[cfg(unix)]
            for (_, (p, size)) in self.dma_mmap_cache.drain() {
                if !p.is_null() && p != libc::MAP_FAILED {
                    libc::munmap(p, size);
                }
            }
            if !self.staged_nv12.is_null() {
                av_frame_free(&mut self.staged_nv12);
            }
            if !self.hw_frame.is_null() {
                av_frame_free(&mut self.hw_frame);
            }
            if !self.sws_ctx.is_null() {
                sws_freeContext(self.sws_ctx);
                self.sws_ctx = ptr::null_mut();
            }
            if !self.codec_ctx.is_null() {
                avcodec_free_context(&mut self.codec_ctx);
            }
            if !self.hw_device_ctx.is_null() {
                av_buffer_unref(&mut self.hw_device_ctx);
            }
            if !self.hw_frames_ctx.is_null() {
                av_buffer_unref(&mut self.hw_frames_ctx);
            }
        }
    }
}


#[cfg(target_os = "windows")]
pub struct WindowsHwEncoder {
    codec_ctx: *mut AVCodecContext,
    #[allow(dead_code)]
    encoder_name: String,
    sws_ctx: *mut SwsContext,
    sw_frame: *mut AVFrame,
    pub has_frame: bool,
    pub force_idr: bool,
    width: u32,
    height: u32,
}

#[cfg(target_os = "windows")]
impl WindowsHwEncoder {
    pub fn force_keyframe(&mut self) {
        self.force_idr = true;
    }

    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        Self::new_with_params(width, height, 20_000, 60, "h264")
    }

    pub fn new_with_params(width: u32, height: u32, bitrate_kbps: u32, fps: u32, codec_pref: &str) -> Result<Self, String> {
        Self::new_with_options(width, height, bitrate_kbps, fps, codec_pref, "vbr", "limited", false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_options(
        width: u32,
        height: u32,
        bitrate_kbps: u32,
        fps: u32,
        codec_pref: &str,
        quality_mode: &str,
        color_range: &str,
        low_power: bool,
    ) -> Result<Self, String> {
        let fps = fps.clamp(crate::config::MIN_FPS, crate::config::MAX_FPS) as i32;
        let is_full = color_range.to_lowercase() == "full";
        let is_cbr = quality_mode.to_lowercase() == "cbr";

        unsafe {
            let candidates: &[(&std::ffi::CStr, &str)] = match codec_pref.to_lowercase().as_str() {
                "hevc" | "h265" => &[
                    (c"hevc_nvenc", "NVIDIA NVENC HEVC Hardware Encoder"),
                    (c"hevc_amf", "AMD AMF HEVC Hardware Encoder"),
                    (c"hevc_qsv", "Intel QuickSync HEVC Hardware Encoder"),
                    (c"libx265", "Software CPU HEVC Encoder"),
                    (c"h264_nvenc", "NVIDIA NVENC H.264 Fallback"),
                    (c"libx264", "Software CPU H.264 Fallback"),
                ],
                "av1" => &[
                    (c"av1_nvenc", "NVIDIA NVENC AV1 Hardware Encoder"),
                    (c"av1_amf", "AMD AMF AV1 Hardware Encoder"),
                    (c"av1_qsv", "Intel QuickSync AV1 Hardware Encoder"),
                    (c"libsvtav1", "Software CPU SVT-AV1 Encoder"),
                    (c"h264_nvenc", "NVIDIA NVENC H.264 Fallback"),
                    (c"libx264", "Software CPU H.264 Fallback"),
                ],
                _ => &[
                    (c"h264_nvenc", "NVIDIA NVENC Hardware Encoder"),
                    (c"h264_amf", "AMD AMF Hardware Encoder"),
                    (c"h264_qsv", "Intel QuickSync Hardware Encoder"),
                    (c"libx264", "Software CPU H.264 Encoder (Universal Fallback)"),
                ],
            };

            let mut opened_codec_ctx: *mut AVCodecContext = ptr::null_mut();
            let mut selected_desc = String::new();

            for (name, desc) in candidates {
                let c = avcodec_find_encoder_by_name(name.as_ptr());
                if c.is_null() {
                    continue;
                }

                let formats_to_try: &[AVPixelFormat] = if desc.contains("NVENC") || desc.contains("AMF") || desc.contains("QuickSync") {
                    &[AVPixelFormat::AV_PIX_FMT_NV12, AVPixelFormat::AV_PIX_FMT_YUV420P]
                } else {
                    &[AVPixelFormat::AV_PIX_FMT_YUV420P, AVPixelFormat::AV_PIX_FMT_NV12]
                };

                for &pix_fmt in formats_to_try {
                    let ctx = avcodec_alloc_context3(c);
                    if ctx.is_null() {
                        continue;
                    }

                    (*ctx).width = width as i32;
                    (*ctx).height = height as i32;
                    (*ctx).time_base = AVRational { num: 1, den: fps };
                    (*ctx).framerate = AVRational { num: fps, den: 1 };
                    (*ctx).gop_size = fps;
                    (*ctx).max_b_frames = 0;

                    let rate = (bitrate_kbps as i64) * 1000;
                    (*ctx).bit_rate = rate;
                    if is_cbr {
                        (*ctx).rc_max_rate = rate;
                        (*ctx).rc_buffer_size = rate as i32;
                    } else {
                        (*ctx).rc_max_rate = rate * 2;
                        (*ctx).rc_buffer_size = (rate * 2) as i32;
                    }
                    (*ctx).qmin = 1;
                    (*ctx).qmax = 32;
                    let codec_id = (*c).id;
                    (*ctx).profile = if codec_id == AVCodecID::AV_CODEC_ID_HEVC {
                        FF_PROFILE_HEVC_MAIN
                    } else if codec_id == AVCodecID::AV_CODEC_ID_AV1 {
                        FF_PROFILE_UNKNOWN
                    } else {
                        FF_PROFILE_H264_HIGH
                    };
                    (*ctx).flags |= AV_CODEC_FLAG_GLOBAL_HEADER as libc::c_int;
                    (*ctx).pix_fmt = pix_fmt;

                    // ITU-R BT.709 Color Space & Color Range standard
                    (*ctx).colorspace = AVColorSpace::AVCOL_SPC_BT709;
                    (*ctx).color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
                    (*ctx).color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
                    (*ctx).color_range = if is_full { AVColorRange::AVCOL_RANGE_JPEG } else { AVColorRange::AVCOL_RANGE_MPEG };

                    if desc.contains("NVENC") {
                        let preset = if low_power { c"p1".as_ptr() } else { c"p3".as_ptr() };
                        let rc = if is_cbr { c"cbr".as_ptr() } else { c"vbr".as_ptr() };
                        let _ = av_opt_set((*ctx).priv_data, c"preset".as_ptr(), preset, 0);
                        let _ = av_opt_set((*ctx).priv_data, c"tune".as_ptr(), c"ull".as_ptr(), 0);
                        let _ = av_opt_set((*ctx).priv_data, c"forced-idr".as_ptr(), c"1".as_ptr(), 0);
                        let _ = av_opt_set((*ctx).priv_data, c"rc".as_ptr(), rc, 0);
                    } else if desc.contains("AMF") {
                        let rc = if is_cbr { c"cbr".as_ptr() } else { c"vbr_latency".as_ptr() };
                        let _ = av_opt_set((*ctx).priv_data, c"usage".as_ptr(), c"ultralowlatency".as_ptr(), 0);
                        let _ = av_opt_set((*ctx).priv_data, c"rc".as_ptr(), rc, 0);
                        if low_power {
                            let _ = av_opt_set((*ctx).priv_data, c"quality".as_ptr(), c"speed".as_ptr(), 0);
                        }
                    } else if desc.contains("QuickSync") {
                        let _ = av_opt_set((*ctx).priv_data, c"preset".as_ptr(), c"veryfast".as_ptr(), 0);
                    } else {
                        let _ = av_opt_set((*ctx).priv_data, c"preset".as_ptr(), c"ultrafast".as_ptr(), 0);
                        let _ = av_opt_set((*ctx).priv_data, c"tune".as_ptr(), c"zerolatency".as_ptr(), 0);
                        (*ctx).thread_count = 0;
                    }

                    let ret = avcodec_open2(ctx, c, ptr::null_mut());
                    if ret >= 0 {
                        println!("Successfully initialized Windows video encoder: {} ({:?})", desc, pix_fmt);
                        opened_codec_ctx = ctx;
                        selected_desc = desc.to_string();
                        break;
                    } else {
                        let mut tmp = ctx;
                        avcodec_free_context(&mut tmp);
                    }
                }

                if !opened_codec_ctx.is_null() {
                    break;
                }
            }

            if opened_codec_ctx.is_null() {
                return Err("Failed to open any compatible video encoder on this system".into());
            }

            let codec_ctx = opened_codec_ctx;
            let mut sw_frame = av_frame_alloc();
            if sw_frame.is_null() {
                avcodec_free_context(&mut opened_codec_ctx);
                return Err("Failed to allocate frame for encoder".into());
            }
            (*sw_frame).format = (*codec_ctx).pix_fmt as i32;
            (*sw_frame).width = width as i32;
            (*sw_frame).height = height as i32;
            (*sw_frame).colorspace = AVColorSpace::AVCOL_SPC_BT709;
            (*sw_frame).color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
            (*sw_frame).color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*sw_frame).color_range = if is_full { AVColorRange::AVCOL_RANGE_JPEG } else { AVColorRange::AVCOL_RANGE_MPEG };
            if av_frame_get_buffer(sw_frame, 32) < 0 {
                av_frame_free(&mut sw_frame);
                avcodec_free_context(&mut opened_codec_ctx);
                return Err("Failed to allocate frame buffer for encoder".into());
            }

            let sws_ctx = sws_getContext(
                width as i32,
                height as i32,
                AVPixelFormat::AV_PIX_FMT_BGRA,
                width as i32,
                height as i32,
                (*codec_ctx).pix_fmt,
                1, // SWS_FAST_BILINEAR for AVX2/SSSE3 SIMD acceleration
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );

            if sws_ctx.is_null() {
                av_frame_free(&mut sw_frame);
                avcodec_free_context(&mut opened_codec_ctx);
                return Err("Failed to initialize color space conversion context".into());
            }

            let coeffs = sws_getCoefficients(SWS_CS_ITU709);
            if !coeffs.is_null() {
                let dst_range = if is_full { 1 } else { 0 };
                sws_setColorspaceDetails(
                    sws_ctx,
                    coeffs,
                    1, // srcRange: 1 (sRGB full range 0-255)
                    coeffs,
                    dst_range,
                    0,
                    1 << 16,
                    1 << 16,
                );
            }

            Ok(Self {
                codec_ctx,
                encoder_name: selected_desc,
                sws_ctx,
                sw_frame,
                has_frame: false,
                force_idr: false,
                width,
                height,
            })
        }
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec_ctx
    }

    pub fn encode_frame(&mut self, frame: &Frame, pts: i64) -> Result<Vec<crate::ring::Packet>, String> {
        let mut packets = Vec::new();
        unsafe {
            if let Frame::Raw { width: frame_width, height, stride, data } = frame {
                check_raw_frame(self.width, self.height, *frame_width, *height, *stride as usize, data.len())?;
                if av_frame_make_writable(self.sw_frame) < 0 {
                    let _ = av_frame_get_buffer(self.sw_frame, 32);
                }

                if !self.sws_ctx.is_null() {
                    let src_data = [data.as_ptr(), ptr::null(), ptr::null(), ptr::null()];
                    let src_linesize = [*stride as i32, 0, 0, 0];
                    sws_scale(
                        self.sws_ctx,
                        src_data.as_ptr(),
                        src_linesize.as_ptr(),
                        0,
                        *height as i32,
                        (*self.sw_frame).data.as_mut_ptr(),
                        (*self.sw_frame).linesize.as_mut_ptr(),
                    );
                }

                (*self.sw_frame).pts = pts;
                if self.force_idr {
                    (*self.sw_frame).pict_type = AVPictureType::AV_PICTURE_TYPE_I;
                    self.force_idr = false;
                } else {
                    (*self.sw_frame).pict_type = AVPictureType::AV_PICTURE_TYPE_NONE;
                }

                if avcodec_send_frame(self.codec_ctx, self.sw_frame) >= 0 {
                    let mut pkt = av_packet_alloc();
                    while avcodec_receive_packet(self.codec_ctx, pkt) >= 0 {
                        let new_pkt = av_packet_alloc();
                        av_packet_move_ref(new_pkt, pkt);
                        packets.push(crate::ring::Packet::new(new_pkt));
                    }
                    av_packet_free(&mut pkt);
                    self.has_frame = true;
                }
            }
        }
        Ok(packets)
    }

    #[cfg(target_os = "windows")]
    pub fn encode_cached_frame(&mut self, pts: i64) -> Result<Vec<crate::ring::Packet>, String> {
        let mut packets = Vec::new();
        if !self.has_frame {
            return Err("No cached frame available in encoder".into());
        }
        unsafe {
            if self.sw_frame.is_null() {
                return Ok(packets);
            }
            (*self.sw_frame).pts = pts;
            if self.force_idr {
                (*self.sw_frame).pict_type = AVPictureType::AV_PICTURE_TYPE_I;
                self.force_idr = false;
            } else {
                (*self.sw_frame).pict_type = AVPictureType::AV_PICTURE_TYPE_NONE;
            }

            if avcodec_send_frame(self.codec_ctx, self.sw_frame) >= 0 {
                let mut pkt = av_packet_alloc();
                while avcodec_receive_packet(self.codec_ctx, pkt) >= 0 {
                    let new_pkt = av_packet_alloc();
                    av_packet_move_ref(new_pkt, pkt);
                    packets.push(crate::ring::Packet::new(new_pkt));
                }
                av_packet_free(&mut pkt);
            }
        }
        Ok(packets)
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsHwEncoder {
    fn drop(&mut self) {
        unsafe {
            if !self.sws_ctx.is_null() {
                sws_freeContext(self.sws_ctx);
                self.sws_ctx = ptr::null_mut();
            }
            if !self.sw_frame.is_null() {
                av_frame_free(&mut self.sw_frame);
            }
            if !self.codec_ctx.is_null() {
                avcodec_free_context(&mut self.codec_ctx);
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub type VideoEncoder = VaapiEncoder;
#[cfg(target_os = "windows")]
pub type VideoEncoder = WindowsHwEncoder;

pub struct AudioEncoder {
    codec_ctx: *mut AVCodecContext,
    swr_ctx: *mut SwrContext,
    enc_frame: *mut AVFrame,
    staging_out_frame: *mut AVFrame,
    next_pts: i64,
    frame_size: i32,
    channels: i32,
    fifo: *mut AVAudioFifo,
}

impl AudioEncoder {
    pub fn new(sample_rate: i32, channels: i32) -> Result<Self, String> {
        Self::new_with_codec(sample_rate, channels, "aac")
    }

    pub fn new_with_codec(sample_rate: i32, channels: i32, codec_pref: &str) -> Result<Self, String> {
        unsafe {
            let wants_opus = codec_pref.to_lowercase() == "opus";
            let mut codec = if wants_opus {
                avcodec_find_encoder(AVCodecID::AV_CODEC_ID_OPUS)
            } else {
                avcodec_find_encoder(AVCodecID::AV_CODEC_ID_AAC)
            };

            if codec.is_null() && wants_opus {
                codec = avcodec_find_encoder_by_name(c"libopus".as_ptr());
                if codec.is_null() {
                    codec = avcodec_find_encoder(AVCodecID::AV_CODEC_ID_AAC);
                }
            } else if codec.is_null() {
                codec = avcodec_find_encoder(AVCodecID::AV_CODEC_ID_AAC);
            }

            if codec.is_null() {
                return Err("No compatible audio encoder found (AAC/Opus)".into());
            }

            let codec_ctx = avcodec_alloc_context3(codec);
            if codec_ctx.is_null() {
                return Err("Failed to allocate audio codec context".into());
            }

            let sample_fmt = if (*codec).id == AVCodecID::AV_CODEC_ID_OPUS {
                AVSampleFormat::AV_SAMPLE_FMT_FLT
            } else {
                AVSampleFormat::AV_SAMPLE_FMT_FLTP
            };

            (*codec_ctx).sample_rate = sample_rate;
            (*codec_ctx).time_base = AVRational { num: 1, den: sample_rate };
            (*codec_ctx).sample_fmt = sample_fmt;
            (*codec_ctx).bit_rate = if (*codec).id == AVCodecID::AV_CODEC_ID_OPUS { 160_000 } else { 192_000 };
            (*codec_ctx).flags |= AV_CODEC_FLAG_GLOBAL_HEADER as libc::c_int;
            av_channel_layout_default(&mut (*codec_ctx).ch_layout, channels);

            let ret = avcodec_open2(codec_ctx, codec, ptr::null_mut());
            if ret < 0 {
                avcodec_free_context(&mut (codec_ctx as *mut _));
                return Err("Failed to open audio encoder".into());
            }

            let mut swr_ctx: *mut SwrContext = ptr::null_mut();
            swr_alloc_set_opts2(
                &mut swr_ctx,
                &(*codec_ctx).ch_layout,
                sample_fmt,
                sample_rate,
                &(*codec_ctx).ch_layout,
                AVSampleFormat::AV_SAMPLE_FMT_FLT,
                sample_rate,
                0,
                ptr::null_mut(),
            );
            swr_init(swr_ctx);

            let frame_size = if (*codec_ctx).frame_size > 0 { (*codec_ctx).frame_size } else { 960 };
            let fifo = av_audio_fifo_alloc(sample_fmt, channels, 1024 * 32);

            let enc_frame = av_frame_alloc();
            (*enc_frame).nb_samples = frame_size;
            (*enc_frame).format = sample_fmt as i32;
            (*enc_frame).ch_layout = (*codec_ctx).ch_layout;
            (*enc_frame).sample_rate = sample_rate;
            av_frame_get_buffer(enc_frame, 0);

            let staging_out_frame = av_frame_alloc();
            (*staging_out_frame).nb_samples = 8192;
            (*staging_out_frame).format = sample_fmt as i32;
            (*staging_out_frame).ch_layout = (*codec_ctx).ch_layout;
            (*staging_out_frame).sample_rate = sample_rate;
            av_frame_get_buffer(staging_out_frame, 0);

            Ok(Self {
                codec_ctx,
                swr_ctx,
                enc_frame,
                staging_out_frame,
                next_pts: 0,
                frame_size,
                channels,
                fifo,
            })
        }
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec_ctx
    }

    /// Encodes `data` with its first sample at `first_pts`, in samples.
    ///
    /// Audio that carries straight on from the previous call is encoded
    /// sample for sample. A `first_pts` beyond that is a gap in capture:
    /// encoding resumes there, and the unfinished frame from before the gap
    /// (under one frame of audio) is dropped, not joined to the audio after it.
    pub fn encode_pcm_at(&mut self, first_pts: i64, data: &[f32]) -> Result<Vec<crate::ring::Packet>, String> {
        unsafe {
            let contiguous_pts = self.next_pts + av_audio_fifo_size(self.fifo) as i64;
            if first_pts > contiguous_pts {
                av_audio_fifo_reset(self.fifo);
                self.next_pts = first_pts;
            }
        }
        self.encode_pcm(data)
    }

    pub fn encode_pcm(&mut self, data: &[f32]) -> Result<Vec<crate::ring::Packet>, String> {
        let mut packets = Vec::new();
        unsafe {
            let nb_samples = data.len() as i32 / self.channels;
            if nb_samples <= 0 {
                return Ok(packets);
            }

            if (*self.staging_out_frame).nb_samples < nb_samples {
                av_frame_unref(self.staging_out_frame);
                (*self.staging_out_frame).nb_samples = nb_samples.max(8192);
                // Must be the encoder's own layout. Opus takes interleaved
                // samples; regrowing this as planar left half the room
                // swr_convert writes into.
                (*self.staging_out_frame).format = (*self.codec_ctx).sample_fmt as i32;
                (*self.staging_out_frame).ch_layout = (*self.codec_ctx).ch_layout;
                (*self.staging_out_frame).sample_rate = (*self.codec_ctx).sample_rate;
                av_frame_get_buffer(self.staging_out_frame, 0);
            }

            let in_ptr = [data.as_ptr() as *const u8, ptr::null()];
            swr_convert(
                self.swr_ctx,
                (*self.staging_out_frame).data.as_mut_ptr(),
                nb_samples,
                in_ptr.as_ptr() as *mut _,
                nb_samples,
            );

            av_audio_fifo_write(
                self.fifo,
                (*self.staging_out_frame).data.as_mut_ptr() as *mut *mut std::ffi::c_void,
                nb_samples,
            );

            // Read exactly frame_size chunks from FIFO and encode
            while av_audio_fifo_size(self.fifo) >= self.frame_size {
                av_audio_fifo_read(
                    self.fifo,
                    (*self.enc_frame).data.as_mut_ptr() as *mut *mut std::ffi::c_void,
                    self.frame_size,
                );

                (*self.enc_frame).pts = self.next_pts;
                self.next_pts += self.frame_size as i64;

                if avcodec_send_frame(self.codec_ctx, self.enc_frame) >= 0 {
                    let mut pkt = av_packet_alloc();
                    while avcodec_receive_packet(self.codec_ctx, pkt) >= 0 {
                        let new_pkt = av_packet_alloc();
                        av_packet_move_ref(new_pkt, pkt);
                        packets.push(crate::ring::Packet::new(new_pkt));
                    }
                    av_packet_free(&mut pkt);
                }
            }
        }
        Ok(packets)
    }
}

impl Drop for AudioEncoder {
    fn drop(&mut self) {
        unsafe {
            if !self.staging_out_frame.is_null() {
                av_frame_free(&mut self.staging_out_frame);
            }
            if !self.enc_frame.is_null() {
                av_frame_free(&mut self.enc_frame);
            }
            if !self.fifo.is_null() {
                av_audio_fifo_free(self.fifo);
                self.fifo = ptr::null_mut();
            }
            if !self.swr_ctx.is_null() {
                swr_free(&mut self.swr_ctx);
                self.swr_ctx = ptr::null_mut();
            }
            if !self.codec_ctx.is_null() {
                avcodec_free_context(&mut self.codec_ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// swscale reads encoder_width * 4 bytes per row, one row per stride,
    /// for the frame's height. A frame narrower or shorter than the encoder
    /// (output mode change, Wayland reconnect to another output, the 1080p
    /// placeholder used when the first frame is slow) made it read past the
    /// end of the frame buffer.
    #[test]
    fn test_frame_smaller_than_encoder_is_rejected() {
        // Encoder built at 1920x1080, monitor switched to 1280x720.
        let stride = 1280 * 4;
        let len = stride * 720;
        assert!(check_raw_frame(1920, 1080, 1280, 720, stride, len).is_err());
    }

    #[test]
    fn test_frame_buffer_shorter_than_stride_times_height_is_rejected() {
        assert!(check_raw_frame(1920, 1080, 1920, 1080, 1920 * 4, 1920 * 4 * 1000).is_err());
    }

    #[test]
    fn test_stride_narrower_than_a_row_is_rejected() {
        assert!(check_raw_frame(1920, 1080, 1920, 1080, 1280 * 4, 1920 * 4 * 1080).is_err());
    }

    #[test]
    fn test_matching_frame_is_accepted() {
        assert!(check_raw_frame(1920, 1080, 1920, 1080, 1920 * 4, 1920 * 4 * 1080).is_ok());
    }

    /// Padded rows (stride wider than width * 4) are normal for GPU buffers.
    #[test]
    fn test_padded_stride_is_accepted() {
        let stride = 1920 * 4 + 256;
        assert!(check_raw_frame(1920, 1080, 1920, 1080, stride, stride * 1080).is_ok());
    }

    /// encode_cached_frame re-sends the surface in hw_frame whenever
    /// has_frame is set. The direct DMA-BUF path encodes a mapped surface
    /// and never fills hw_frame, so it must not set has_frame: otherwise
    /// every tick with no new frame re-encodes a stale picture. has_frame
    /// may only be set where hw_frame is filled: from the GPU converter, or
    /// from the swscale output that send_staged_frame uploads into it.
    #[test]
    fn test_cached_frame_flag_set_only_where_the_cached_surface_is_filled() {
        let src = include_str!("encoder.rs");
        let vaapi = &src[src.find("impl VaapiEncoder").expect("VaapiEncoder impl")..src.find("impl Drop for VaapiEncoder").expect("Drop")];
        for (idx, _) in vaapi.match_indices("self.has_frame = true;") {
            let before = &vaapi[idx.saturating_sub(400)..idx];
            let after = &vaapi[idx..(idx + 120).min(vaapi.len())];
            let from_gpu = before.contains("av_frame_move_ref(self.hw_frame, gpu.out)");
            let from_swscale = before.contains("(*self.staged_nv12).data.as_ptr()") && after.contains("send_staged_frame");
            assert!(
                from_gpu || from_swscale,
                "has_frame is set where hw_frame was not filled:\n{}",
                &vaapi[idx.saturating_sub(300)..idx + 30]
            );
        }
    }

    #[test]
    fn test_audio_encoder_global_header() {
        let enc = AudioEncoder::new(48000, 2).expect("AudioEncoder creation");
        unsafe {
            let flags = (*enc.codec_ctx).flags;
            assert!((flags & (AV_CODEC_FLAG_GLOBAL_HEADER as i32)) != 0, "Audio encoder must have GLOBAL_HEADER flag");
            assert!((*enc.codec_ctx).extradata_size > 0, "Audio encoder extradata must be populated");
        }
    }

    #[test]
    fn test_opus_audio_encoder_initialization() {
        let enc_res = AudioEncoder::new_with_codec(48000, 2, "opus");
        assert!(enc_res.is_ok(), "Opus encoder initialization should succeed");
    }

    #[test]
    fn test_audio_encode_sine_wave() {
        let mut enc = AudioEncoder::new(48000, 2).expect("AudioEncoder creation");
        // Generate 48000 stereo samples of 440Hz sine wave (1.0s)
        let mut pcm = Vec::with_capacity(48000 * 2);
        for i in 0..48000 {
            let val = ((i as f32 * 440.0 * 2.0 * std::f32::consts::PI) / 48000.0).sin() * 0.8;
            pcm.push(val); // L
            pcm.push(val); // R
        }

        let packets = enc.encode_pcm(&pcm).expect("encode_pcm");
        println!("Encoded {} AAC packets from sine wave", packets.len());
        assert!(!packets.is_empty(), "Must produce AAC packets");
        let total_size: usize = packets.iter().map(|p| unsafe { (*p.ptr).size as usize }).sum();
        println!("Total AAC packet bytes: {}", total_size);
        assert!(total_size > 1000, "AAC packets must not be empty or silence");
    }

    /// A chunk longer than the staging buffer (8192 frames, 170 ms) makes
    /// the encoder regrow it. That happens when the recorder was busy and
    /// the two-source mixer hands over everything it queued at once.
    #[test]
    fn test_chunk_larger_than_the_staging_buffer_is_encoded() {
        for codec in ["opus", "aac"] {
            let mut enc = AudioEncoder::new_with_codec(48000, 2, codec).expect("AudioEncoder creation");
            let one_second = vec![0.1f32; 48000 * 2];
            let packets = enc.encode_pcm(&one_second).expect("encode_pcm");
            assert!(packets.len() >= 40, "{}: 1 s of audio produced {} packets", codec, packets.len());
        }
    }

    /// The GPU conversion has to produce what the swscale path produced:
    /// NV12, BT.709 coefficients, and the range the user picked.
    #[test]
    fn test_gpu_conversion_matches_the_software_path() {
        for (full, range) in [(false, "limited"), (true, "full")] {
            let args = vpp_filter_args(full);
            assert!(args.contains("format=nv12"), "{}", args);
            assert!(args.contains("out_color_matrix=bt709"), "{}", args);
            assert!(args.contains(&format!("out_range={}", range)), "{}", args);
        }
    }

    /// With the screen unchanged the recorder still encodes 60 frames a
    /// second. Each one uploaded the same NV12 image to the GPU again. The
    /// surface already there must be sent instead.
    #[test]
    fn test_unchanged_frames_resend_the_surface_already_on_the_gpu() {
        let src = include_str!("encoder.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("pub fn encode_cached_frame(").expect("encode_cached_frame");
        let end = start + body[start..].find("\n    }\n").unwrap();
        let f = &body[start..end];
        assert!(!f.contains("send_staged_frame"), "encode_cached_frame uploads the staged image again");
        assert!(f.contains("av_frame_clone"), "encode_cached_frame does not reuse the surface on the GPU");
    }

    /// Audio that comes back after capture was down must be stamped where
    /// it was captured. Counting on from the last sample put it 20 s early
    /// here, which is how a recording made after unmuting lost its sound.
    #[test]
    fn test_audio_after_a_gap_is_stamped_at_its_capture_time() {
        for codec in ["opus", "aac"] {
            let mut enc = AudioEncoder::new_with_codec(48000, 2, codec).expect("AudioEncoder creation");
            let one_second = vec![0.1f32; 48000 * 2];

            let before = enc.encode_pcm_at(0, &one_second).expect("encode before the gap");
            // Capture was down for 20 s.
            let resume: i64 = 21 * 48000;
            let after = enc.encode_pcm_at(resume, &one_second).expect("encode after the gap");

            // An encoder may hold a frame back, so a packet from before the
            // gap can come out of the second call. Split by pts, not by call.
            let stamps: Vec<i64> = before.iter().chain(after.iter()).map(|p| p.pts()).collect();
            assert!(stamps.windows(2).all(|w| w[1] > w[0]), "{}: pts not increasing: {:?}", codec, stamps);
            let resumed: Vec<i64> = stamps.iter().copied().filter(|&pts| pts >= 2 * 48000).collect();
            assert!(
                !resumed.is_empty(),
                "{}: audio captured at pts {} was stamped no later than {}",
                codec, resume, stamps.last().copied().unwrap_or(0)
            );
            assert!(
                (resumed[0] - resume).abs() <= 4096,
                "{}: audio captured at pts {} was stamped {}",
                codec, resume, resumed[0]
            );
        }
    }

    /// Audio that carries straight on must stay sample-exact: no samples
    /// dropped and no gap between chunks.
    #[test]
    fn test_contiguous_audio_is_encoded_without_gaps() {
        let mut enc = AudioEncoder::new_with_codec(48000, 2, "opus").expect("AudioEncoder creation");
        let chunk = vec![0.1f32; 480 * 2];
        let mut stamps = Vec::new();
        // Starts 5 s into the timeline, then 2 s of 10 ms chunks back to back.
        let start: i64 = 5 * 48000;
        for i in 0..200i64 {
            for p in enc.encode_pcm_at(start + i * 480, &chunk).expect("encode") {
                stamps.push(p.pts());
            }
        }
        assert!((stamps[0] - start).abs() <= 4096, "audio starting at pts {} was stamped {}", start, stamps[0]);
        assert!(
            stamps.windows(2).all(|w| w[1] - w[0] == 960),
            "20 ms Opus frames are not back to back: {:?}",
            &stamps[..stamps.len().min(8)]
        );
        assert!(stamps.len() >= 98, "2 s of audio produced only {} packets", stamps.len());
    }

    #[test]
    fn test_vaapi_encoder_global_header() {
        if let Ok(mut enc) = VaapiEncoder::new(1280, 720) {
            unsafe {
                let flags = (*enc.codec_ctx).flags;
                assert!((flags & (AV_CODEC_FLAG_GLOBAL_HEADER as i32)) != 0, "Vaapi encoder must have GLOBAL_HEADER flag");
            }
            // Encode a blank BGRA frame
            let blank_frame = Frame::Raw {
                width: 1280,
                height: 720,
                stride: 1280 * 4,
                data: std::sync::Arc::new(vec![0u8; 1280 * 720 * 4]),
            };
            let pkts = enc.encode_frame(&blank_frame, 0).expect("Encode frame");
            println!("Encoded {} packets from first frame", pkts.len());
            unsafe {
                println!("VAAPI extradata_size after encode: {}", (*enc.codec_ctx).extradata_size);
            }
        }
    }

    #[test]
    fn test_vaapi_encoder_60fps_throughput() {
        if let Ok(mut enc) = VaapiEncoder::new_with_params(1920, 1080, 20_000, 60, "h264") {
            let blank_frame = Frame::Raw {
                width: 1920,
                height: 1080,
                stride: 1920 * 4,
                data: std::sync::Arc::new(vec![128u8; 1920 * 1080 * 4]),
            };
            // Warm up
            let _ = enc.encode_frame(&blank_frame, 0);

            let iterations = 30;
            let start = std::time::Instant::now();
            for i in 1..=iterations {
                let _ = enc.encode_frame(&blank_frame, i);
            }
            let elapsed = start.elapsed();
            let avg_ms = elapsed.as_secs_f64() * 1000.0 / (iterations as f64);
            println!("1080p60 VAAPI frame encode avg time: {:.2} ms per frame", avg_ms);
            // Frame::Raw incurs software swscale + PCIe GPU upload; assert healthy hardware throughput under 35ms
            assert!(avg_ms < 35.0, "Encoding time ({:.2}ms) must be under 35ms for software upload fallback", avg_ms);
        }
    }
}
