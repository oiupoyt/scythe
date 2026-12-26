//! FFmpeg objects that free themselves.

use crate::capture::target::{Rect, View};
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

/// Converts captured pixels to the encoder's format on the CPU: the part of
/// a frame a view names, scaled into its place on the canvas.
pub(super) struct Scaler {
    /// For the shape below. Null until the first frame.
    context: *mut SwsContext,
    /// Area width and height, and the place, it was made for.
    shape: Option<(u32, u32, Rect)>,
    output: AvFrame,
    format: AVPixelFormat,
    full_range: bool,
}

impl Scaler {
    /// For a canvas of the given size.
    pub(super) fn new(format: AVPixelFormat, width: u32, height: u32, full_range: bool) -> Result<Self, String> {
        let mut output = AvFrame::image(format, width, height)?;
        set_colour(output.get(), full_range);
        Ok(Self { context: ptr::null_mut(), shape: None, output, format, full_range })
    }

    fn canvas(&mut self) -> (u32, u32) {
        let out = self.output.get();
        (out.width as u32, out.height as u32)
    }

    /// Sets up swscale for an area of this size going to this place.
    fn prepare(&mut self, view: &View) -> Result<(), String> {
        let shape = (view.area.width, view.area.height, view.place);
        if self.shape == Some(shape) {
            return Ok(());
        }
        unsafe {
            sws_freeContext(self.context);
            self.shape = None;
            self.context = sws_getContext(
                view.area.width as i32,
                view.area.height as i32,
                AVPixelFormat::AV_PIX_FMT_BGRA,
                view.place.width as i32,
                view.place.height as i32,
                self.format,
                1, // SWS_FAST_BILINEAR, which has SIMD code
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            if self.context.is_null() {
                return Err("cannot set up colour conversion".into());
            }
            let bt709 = sws_getCoefficients(SWS_CS_ITU709);
            if !bt709.is_null() {
                // The screen has full range.
                sws_setColorspaceDetails(self.context, bt709, 1, bt709, self.full_range as i32, 0, 1 << 16, 1 << 16);
            }
        }
        self.shape = Some(shape);
        Ok(())
    }

    /// # Safety
    /// `pixels` must point to `stride` readable bytes for every row of the
    /// frame the view's area lies in, and the area must lie inside it.
    pub(super) unsafe fn convert(&mut self, pixels: *const u8, stride: i32, view: &View) -> Result<&mut AvFrame, String> {
        let canvas = self.canvas();
        let planes = Planes::of(self.format).ok_or("cannot place a picture in this pixel format")?;
        if !Rect::sized(canvas.0, canvas.1).contains(&view.place) || view.place.is_empty() || view.area.is_empty() {
            return Err(format!("{:?} does not fit a {}x{} picture", view.place, canvas.0, canvas.1));
        }
        self.prepare(view)?;
        unsafe {
            // The encoder may still hold the previous image.
            check(av_frame_make_writable(self.output.as_ptr()), "cannot reuse an image")?;
            let letterboxed = view.place != Rect::sized(canvas.0, canvas.1);
            let out = self.output.get();
            if letterboxed {
                planes.fill_black(out, self.full_range);
            }
            let first = pixels.add(view.area.y as usize * stride as usize + view.area.x as usize * 4);
            let source = [first, ptr::null(), ptr::null(), ptr::null()];
            let strides = [stride, 0, 0, 0];
            let target = planes.at(out, view.place);
            let rows = sws_scale(
                self.context,
                source.as_ptr(),
                strides.as_ptr(),
                0,
                view.area.height as i32,
                target.as_ptr(),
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

/// Puts an NV12 picture on a black canvas of another size. The GPU scales a
/// resized window; the bars around it are painted here, where they come out
/// black on every driver.
pub(super) struct Letterbox {
    canvas: AvFrame,
    full_range: bool,
}

impl Letterbox {
    pub(super) fn new(width: u32, height: u32, full_range: bool) -> Result<Self, String> {
        let mut canvas = AvFrame::image(AVPixelFormat::AV_PIX_FMT_NV12, width, height)?;
        set_colour(canvas.get(), full_range);
        Ok(Self { canvas, full_range })
    }

    /// The canvas with `picture`, an NV12 image of the place's size, in its place.
    pub(super) fn place(&mut self, picture: &mut AvFrame, place: Rect) -> Result<&mut AvFrame, String> {
        let source = picture.get();
        if source.format != AVPixelFormat::AV_PIX_FMT_NV12 as i32 || (source.width as u32, source.height as u32) != (place.width, place.height) {
            return Err(format!("cannot place a {}x{} picture in {:?}", source.width, source.height, place));
        }
        unsafe {
            // The encoder may still hold the previous image.
            check(av_frame_make_writable(self.canvas.as_ptr()), "cannot reuse an image")?;
            let canvas = self.canvas.get();
            if !Rect::sized(canvas.width as u32, canvas.height as u32).contains(&place) {
                return Err(format!("{:?} is not on the canvas", place));
            }
            Planes::Nv12.fill_black(canvas, self.full_range);
            let target = Planes::Nv12.at(canvas, place);
            // Luma row by row, then the half-height plane of blue and red.
            for (plane, rows) in [(0, place.height as usize), (1, place.height as usize / 2)] {
                for row in 0..rows {
                    let from = source.data[plane].add(row * source.linesize[plane] as usize);
                    let to = target[plane].add(row * canvas.linesize[plane] as usize);
                    ptr::copy_nonoverlapping(from, to, place.width as usize);
                }
            }
        }
        Ok(&mut self.canvas)
    }
}

/// How the encoder's pixel formats lay out their planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Planes {
    /// Luma, then one plane of interleaved blue and red at half size.
    Nv12,
    /// Luma, then blue and red each in a plane at half size.
    Yuv420p,
}

impl Planes {
    fn of(format: AVPixelFormat) -> Option<Self> {
        match format {
            AVPixelFormat::AV_PIX_FMT_NV12 => Some(Self::Nv12),
            AVPixelFormat::AV_PIX_FMT_YUV420P => Some(Self::Yuv420p),
            _ => None,
        }
    }

    /// Where a place on the canvas starts in each plane. The place starts on
    /// even pixels, so the half-size planes line up.
    ///
    /// # Safety
    /// The place must lie inside the image.
    unsafe fn at(self, image: &AVFrame, place: Rect) -> [*mut u8; 4] {
        let (x, y) = (place.x as usize, place.y as usize);
        let offset = |plane: usize, x: usize, y: usize| unsafe { image.data[plane].add(y * image.linesize[plane] as usize + x) };
        match self {
            Self::Nv12 => [offset(0, x, y), offset(1, x, y / 2), ptr::null_mut(), ptr::null_mut()],
            Self::Yuv420p => [offset(0, x, y), offset(1, x / 2, y / 2), offset(2, x / 2, y / 2), ptr::null_mut()],
        }
    }

    /// Paints the whole image black.
    ///
    /// # Safety
    /// The image must be writable and of this format.
    unsafe fn fill_black(self, image: &mut AVFrame, full_range: bool) {
        let (width, height) = (image.width as usize, image.height as usize);
        let luma = if full_range { 0 } else { 16 };
        let fill = |plane: usize, bytes: usize, rows: usize, value: u8| {
            for row in 0..rows {
                unsafe { ptr::write_bytes(image.data[plane].add(row * image.linesize[plane] as usize), value, bytes) };
            }
        };
        fill(0, width, height, luma);
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        match self {
            Self::Nv12 => fill(1, half_width * 2, half_height, 128),
            Self::Yuv420p => {
                fill(1, half_width, half_height, 128);
                fill(2, half_width, half_height, 128);
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A BGRA picture where every pixel differs from its neighbours.
    fn picture(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[(x * 7 + y) as u8, (y * 5 + x * 3) as u8, (x * y) as u8, 255]);
            }
        }
        pixels
    }

    /// The bytes of an NV12 image, row by row, without padding.
    fn planes(image: &mut AvFrame) -> (Vec<u8>, Vec<u8>) {
        let raw = image.get();
        let (width, height) = (raw.width as usize, raw.height as usize);
        let rows = |plane: usize, bytes: usize, count: usize| -> Vec<u8> {
            (0..count)
                .flat_map(|row| unsafe { std::slice::from_raw_parts(raw.data[plane].add(row * raw.linesize[plane] as usize), bytes) }.to_vec())
                .collect()
        };
        (rows(0, width, height), rows(1, width, height / 2))
    }

    fn convert(pixels: &[u8], stride: u32, view: View, canvas: (u32, u32)) -> (Vec<u8>, Vec<u8>) {
        let mut scaler = Scaler::new(AVPixelFormat::AV_PIX_FMT_NV12, canvas.0, canvas.1, false).unwrap();
        planes(unsafe { scaler.convert(pixels.as_ptr(), stride as i32, &view) }.unwrap())
    }

    /// A region is the same pixels as the screen has there: cropping first
    /// and converting the crop gives the same image.
    #[test]
    fn test_a_cropped_region_has_the_pixels_of_the_screen() {
        let (width, height) = (64u32, 48u32);
        let screen = picture(width, height);
        let area = Rect::new(10, 6, 24, 16);
        let cropped: Vec<u8> = (area.y..area.y + area.height as i32)
            .flat_map(|y| {
                let start = (y as u32 * width * 4 + area.x as u32 * 4) as usize;
                screen[start..start + area.width as usize * 4].to_vec()
            })
            .collect();
        let expected = convert(&cropped, area.width * 4, View::whole(area.width, area.height), (24, 16));
        let got = convert(&screen, width * 4, View { area, place: Rect::sized(24, 16) }, (24, 16));
        assert!(largest_difference(&got.0, &expected.0) <= 1 && largest_difference(&got.1, &expected.1) <= 1);
        // One pixel off is told apart.
        let shifted = convert(&screen, width * 4, View { area: Rect { x: 11, ..area }, place: Rect::sized(24, 16) }, (24, 16));
        assert!(largest_difference(&shifted.0, &expected.0) > 1, "the comparison sees nothing");
    }

    /// SIMD and plain code may round differently, depending on how the
    /// memory is aligned.
    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
    }

    /// Around a letterboxed picture the canvas is black, and the picture is
    /// the same as on a canvas of its own size.
    #[test]
    fn test_a_letterboxed_picture_has_black_bars() {
        let pixels = picture(32, 32);
        let alone = convert(&pixels, 128, View::whole(32, 32), (32, 32));
        let place = Rect::new(16, 8, 32, 32);
        let (luma, chroma) = convert(&pixels, 128, View { area: Rect::sized(32, 32), place }, (64, 48));
        for y in 0..48usize {
            for x in 0..64usize {
                let inside = place.contains(&Rect::new(x as i32, y as i32, 1, 1));
                let value = luma[y * 64 + x];
                if inside {
                    assert!(value.abs_diff(alone.0[(y - 8) * 32 + (x - 16)]) <= 1, "picture pixel {},{}", x, y);
                } else {
                    assert_eq!(value, 16, "bar pixel {},{} is not black", x, y);
                }
            }
        }
        for y in 0..24usize {
            for x in 0..64usize {
                let inside = (4..20).contains(&y) && (16..48).contains(&x);
                if inside {
                    assert!(chroma[y * 64 + x].abs_diff(alone.1[(y - 4) * 32 + (x - 16)]) <= 1);
                } else {
                    assert_eq!(chroma[y * 64 + x], 128, "bar colour at {},{}", x, y);
                }
            }
        }
    }

    /// A smaller window scaled up into the canvas fills its place.
    #[test]
    fn test_a_scaled_picture_fills_its_place() {
        let pixels = vec![255u8; 16 * 16 * 4];
        let place = Rect::new(8, 0, 32, 32);
        let (luma, _) = convert(&pixels, 64, View { area: Rect::sized(16, 16), place }, (48, 32));
        assert!(luma.iter().enumerate().all(|(i, &y)| if (8..40).contains(&(i % 48)) { y == 235 } else { y == 16 }));
    }

    /// Bars painted by the GPU came out green on radeonsi.
    #[test]
    fn test_a_picture_scaled_on_the_gpu_is_placed_between_black_bars() {
        let pixels = picture(32, 32);
        let mut scaler = Scaler::new(AVPixelFormat::AV_PIX_FMT_NV12, 32, 32, false).unwrap();
        let alone = unsafe { scaler.convert(pixels.as_ptr(), 128, &View::whole(32, 32)) }.unwrap();
        let expected = planes(alone);
        let mut letterbox = Letterbox::new(64, 48, false).unwrap();
        let place = Rect::new(16, 8, 32, 32);
        let (luma, chroma) = planes(letterbox.place(alone, place).unwrap());
        for y in 0..48usize {
            for x in 0..64usize {
                let inside = (8..40).contains(&y) && (16..48).contains(&x);
                let want = if inside { expected.0[(y - 8) * 32 + x - 16] } else { 16 };
                assert_eq!(luma[y * 64 + x], want, "luma at {},{}", x, y);
            }
        }
        for y in 0..24usize {
            for x in 0..64usize {
                let inside = (4..20).contains(&y) && (16..48).contains(&x);
                let want = if inside { expected.1[(y - 4) * 32 + x - 16] } else { 128 };
                assert_eq!(chroma[y * 64 + x], want, "colour at {},{}", x, y);
            }
        }
        assert!(letterbox.place(alone, Rect::new(40, 0, 32, 32)).is_err(), "placed past the canvas");
    }

    #[test]
    fn test_a_place_off_the_canvas_is_refused() {
        let pixels = picture(16, 16);
        let mut scaler = Scaler::new(AVPixelFormat::AV_PIX_FMT_NV12, 16, 16, false).unwrap();
        let view = View { area: Rect::sized(16, 16), place: Rect::new(8, 8, 16, 16) };
        assert!(unsafe { scaler.convert(pixels.as_ptr(), 64, &view) }.is_err());
    }
}
