//! FFmpeg objects that free themselves.

use crate::ring::Packet;
use ffmpeg_next::ffi::*;
use std::ptr;

/// An FFmpeg error code in words, "Permission denied" for example.
pub fn error_text(code: i32) -> String {
    let mut text = [0 as std::ffi::c_char; 128];
    unsafe {
        av_strerror(code, text.as_mut_ptr(), text.len());
        std::ffi::CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    }
}

pub(super) fn check(code: i32, what: &str) -> Result<i32, String> {
    if code < 0 { Err(format!("{} ({})", what, error_text(code))) } else { Ok(code) }
}

pub(super) struct AvFrame(*mut AVFrame);

impl AvFrame {
    pub(super) fn new() -> Result<Self, String> {
        let frame = unsafe { av_frame_alloc() };
        if frame.is_null() { Err("out of memory".into()) } else { Ok(Self(frame)) }
    }

    /// An image in memory.
    pub(super) fn image(format: AVPixelFormat, width: u32, height: u32) -> Result<Self, String> {
        let mut frame = Self::new()?;
        let raw = frame.get();
        raw.format = format as i32;
        raw.width = width as i32;
        raw.height = height as i32;
        check(unsafe { av_frame_get_buffer(frame.as_ptr(), 32) }, "cannot allocate an image")?;
        Ok(frame)
    }

    /// An unused surface from a pool on the GPU.
    pub(super) fn from_pool(pool: &BufferRef) -> Result<Self, String> {
        let frame = Self::new()?;
        check(unsafe { av_hwframe_get_buffer(pool.as_ptr(), frame.as_ptr(), 0) }, "no free surface on the GPU")?;
        Ok(frame)
    }

    /// Another reference to the same image.
    pub(super) fn share(&self) -> Result<Self, String> {
        let frame = unsafe { av_frame_clone(self.0) };
        if frame.is_null() { Err("cannot reference the image".into()) } else { Ok(Self(frame)) }
    }

    pub(super) fn as_ptr(&self) -> *mut AVFrame {
        self.0
    }

    pub(super) fn get(&mut self) -> &mut AVFrame {
        unsafe { &mut *self.0 }
    }

    /// Sets the time, and whether it has to become a keyframe.
    pub(super) fn stamp(&mut self, pts: i64, keyframe: bool) {
        let raw = self.get();
        raw.pts = pts;
        raw.pict_type = if keyframe { AVPictureType::AV_PICTURE_TYPE_I } else { AVPictureType::AV_PICTURE_TYPE_NONE };
    }
}

impl Drop for AvFrame {
    fn drop(&mut self) {
        unsafe { av_frame_free(&mut self.0) };
    }
}

/// A counted reference to a device or surface pool.
pub(super) struct BufferRef(*mut AVBufferRef);

impl BufferRef {
    /// Takes over a reference. `what` says what is missing if it is null.
    pub(super) fn take(buffer: *mut AVBufferRef, what: &str) -> Result<Self, String> {
        if buffer.is_null() { Err(what.to_string()) } else { Ok(Self(buffer)) }
    }

    /// A pool of surfaces on a device. `format` is the format in them.
    pub(super) fn surface_pool(device: &BufferRef, format: AVPixelFormat, width: u32, height: u32, count: i32) -> Result<Self, String> {
        unsafe {
            let pool = Self::take(av_hwframe_ctx_alloc(device.0), "cannot allocate a surface pool")?;
            let context = &mut *((*pool.0).data as *mut AVHWFramesContext);
            context.format = AVPixelFormat::AV_PIX_FMT_VAAPI;
            context.sw_format = format;
            context.width = width as i32;
            context.height = height as i32;
            context.initial_pool_size = count;
            check(av_hwframe_ctx_init(pool.0), "the driver has no surfaces of this kind")?;
            Ok(pool)
        }
    }

    pub(super) fn as_ptr(&self) -> *mut AVBufferRef {
        self.0
    }

    /// A new reference, for FFmpeg to own.
    pub(super) fn another(&self) -> *mut AVBufferRef {
        unsafe { av_buffer_ref(self.0) }
    }
}

impl Drop for BufferRef {
    fn drop(&mut self) {
        unsafe { av_buffer_unref(&mut self.0) };
    }
}

/// An encoder.
pub(super) struct Codec(*mut AVCodecContext);

impl Codec {
    pub(super) fn new(codec: *const AVCodec) -> Result<Self, String> {
        let context = unsafe { avcodec_alloc_context3(codec) };
        if context.is_null() { Err("cannot allocate the encoder".into()) } else { Ok(Self(context)) }
    }

    pub(super) fn as_ptr(&self) -> *mut AVCodecContext {
        self.0
    }

    pub(super) fn get(&mut self) -> &mut AVCodecContext {
        unsafe { &mut *self.0 }
    }

    /// Sets an option of this particular encoder. One it does not have, or a
    /// value it does not take, leaves its default.
    pub(super) fn option(&mut self, name: &std::ffi::CStr, value: &std::ffi::CStr) {
        unsafe { av_opt_set((*self.0).priv_data, name.as_ptr(), value.as_ptr(), 0) };
    }

    pub(super) fn open(&mut self) -> Result<(), String> {
        check(unsafe { avcodec_open2(self.0, ptr::null(), ptr::null_mut()) }, "the encoder did not open").map(|_| ())
    }

    /// Encodes a frame and collects the packets that are ready.
    pub(super) fn encode(&mut self, frame: &AvFrame, packets: &mut Vec<Packet>) -> Result<(), String> {
        unsafe {
            check(avcodec_send_frame(self.0, frame.as_ptr()), "the encoder refused a frame")?;
            loop {
                let packet = av_packet_alloc();
                if packet.is_null() {
                    return Err("out of memory".into());
                }
                // Frees the packet if nothing was put in it.
                let packet = Packet::new(packet);
                match avcodec_receive_packet(self.0, packet.ptr) {
                    code if code == -libc::EAGAIN || code == AVERROR_EOF => return Ok(()),
                    code => check(code, "encoding failed")?,
                };
                packets.push(packet);
            }
        }
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        unsafe { avcodec_free_context(&mut self.0) };
    }
}

/// Converts captured pixels to the encoder's format on the CPU.
pub(super) struct Scaler {
    context: *mut SwsContext,
    output: AvFrame,
    height: u32,
}

impl Scaler {
    pub(super) fn new(format: AVPixelFormat, width: u32, height: u32, full_range: bool) -> Result<Self, String> {
        let mut output = AvFrame::image(format, width, height)?;
        set_colour(output.get(), full_range);
        unsafe {
            let context = sws_getContext(
                width as i32,
                height as i32,
                AVPixelFormat::AV_PIX_FMT_BGRA,
                width as i32,
                height as i32,
                format,
                1, // SWS_FAST_BILINEAR, which has SIMD code
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if context.is_null() {
                return Err("cannot set up colour conversion".into());
            }
            let scaler = Self { context, output, height };
            let bt709 = sws_getCoefficients(SWS_CS_ITU709);
            if !bt709.is_null() {
                // The screen has full range.
                sws_setColorspaceDetails(context, bt709, 1, bt709, full_range as i32, 0, 1 << 16, 1 << 16);
            }
            Ok(scaler)
        }
    }

    /// # Safety
    /// `pixels` must point to `stride` readable bytes for every row.
    pub(super) unsafe fn convert(&mut self, pixels: *const u8, stride: i32) -> Result<&mut AvFrame, String> {
        unsafe {
            // The encoder may still hold the previous image.
            check(av_frame_make_writable(self.output.as_ptr()), "cannot reuse an image")?;
            let planes = [pixels, ptr::null(), ptr::null(), ptr::null()];
            let strides = [stride, 0, 0, 0];
            let out = self.output.get();
            let rows = sws_scale(
                self.context,
                planes.as_ptr(),
                strides.as_ptr(),
                0,
                self.height as i32,
                out.data.as_ptr(),
                out.linesize.as_ptr(),
            );
            check(rows, "colour conversion failed")?;
        }
        Ok(&mut self.output)
    }

    /// The image converted last.
    pub(super) fn output(&mut self) -> &mut AvFrame {
        &mut self.output
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        unsafe { sws_freeContext(self.context) };
    }
}

pub(super) fn range(full: bool) -> AVColorRange {
    if full { AVColorRange::AVCOL_RANGE_JPEG } else { AVColorRange::AVCOL_RANGE_MPEG }
}

/// Marks an image as BT.709.
fn set_colour(frame: &mut AVFrame, full_range: bool) {
    frame.colorspace = AVColorSpace::AVCOL_SPC_BT709;
    frame.color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
    frame.color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
    frame.color_range = range(full_range);
}
