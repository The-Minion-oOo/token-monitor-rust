//! The video encoder of macOS.

use super::{BITS_PER_SECOND, FPS, Kind};
use block2::{DynBlock, RcBlock};
use objc2::encode::{Encode, Encoding};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString, NSURL, ns_string};
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Two planes, with the levels of video.
const FORMAT: u32 = u32::from_be_bytes(*b"420v");
/// It never takes this long to make room for another frame, or to write the last ones.
const PATIENCE: Duration = Duration::from_secs(30);
const WRITING: isize = 1;
const COMPLETED: isize = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct Time {
    value: i64,
    scale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: These are the fields of `CMTime`.
unsafe impl Encode for Time {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

fn at(frame: i64) -> Time {
    Time {
        value: frame,
        scale: FPS as i32,
        // It is a valid time.
        flags: 1,
        epoch: 0,
    }
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVFileTypeMPEG4: &'static NSString;
    static AVMediaTypeVideo: &'static NSString;
    static AVVideoCodecKey: &'static NSString;
    static AVVideoWidthKey: &'static NSString;
    static AVVideoHeightKey: &'static NSString;
    static AVVideoCompressionPropertiesKey: &'static NSString;
    static AVVideoAverageBitRateKey: &'static NSString;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVImageBufferColorPrimariesKey: *const c_void;
    static kCVImageBufferColorPrimaries_ITU_R_709_2: *const c_void;
    static kCVImageBufferTransferFunctionKey: *const c_void;
    static kCVImageBufferTransferFunction_ITU_R_709_2: *const c_void;
    static kCVImageBufferYCbCrMatrixKey: *const c_void;
    static kCVImageBufferYCbCrMatrix_ITU_R_709_2: *const c_void;

    fn CVPixelBufferCreate(
        allocator: *const c_void,
        width: usize,
        height: usize,
        format: u32,
        attributes: *const c_void,
        buffer: *mut *mut c_void,
    ) -> i32;
    fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: *mut c_void, plane: usize) -> *mut u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferRelease(buffer: *mut c_void);
    fn CVBufferSetAttachment(
        buffer: *mut c_void,
        key: *const c_void,
        value: *const c_void,
        mode: u32,
    );
}

/// A frame that is given back when this goes.
struct Buffer(NonNull<c_void>);

impl Buffer {
    fn new(planes: &[u8], [width, height]: [usize; 2]) -> Result<Self, String> {
        let mut buffer = null_mut();
        // SAFETY: Each row that is copied fits into the rows of the buffer, which is locked.
        unsafe {
            let made = CVPixelBufferCreate(null(), width, height, FORMAT, null(), &mut buffer);
            let buffer = NonNull::new(buffer).ok_or_else(|| format!("No frame: {made}"))?;
            let frame = Self(buffer);
            let buffer = buffer.as_ptr();
            for (key, value) in [
                (
                    kCVImageBufferColorPrimariesKey,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
                (
                    kCVImageBufferTransferFunctionKey,
                    kCVImageBufferTransferFunction_ITU_R_709_2,
                ),
                (
                    kCVImageBufferYCbCrMatrixKey,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                ),
            ] {
                const PROPAGATE: u32 = 1;
                CVBufferSetAttachment(buffer, key, value, PROPAGATE);
            }
            if CVPixelBufferLockBaseAddress(buffer, 0) != 0 {
                return Err("The frame can't be written".into());
            }
            let (bright, tint) = planes.split_at(width * height);
            for (plane, rows) in [bright, tint].into_iter().enumerate() {
                let start = CVPixelBufferGetBaseAddressOfPlane(buffer, plane);
                let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
                for (index, row) in rows.chunks_exact(width).enumerate() {
                    start
                        .add(index * stride)
                        .copy_from_nonoverlapping(row.as_ptr(), width);
                }
            }
            CVPixelBufferUnlockBaseAddress(buffer, 0);
            Ok(frame)
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: It was made by this and is given back once.
        unsafe { CVPixelBufferRelease(self.0.as_ptr()) };
    }
}

pub(super) fn kind() -> Result<Kind, String> {
    Ok(Kind {
        name: "MP4 Video",
        extension: "mp4",
    })
}

pub(super) struct Encoder {
    writer: Retained<AnyObject>,
    input: Retained<AnyObject>,
    adaptor: Retained<AnyObject>,
    size: [usize; 2],
    count: i64,
}

impl Encoder {
    pub(super) fn new(path: &Path, size: [u32; 2]) -> Result<Self, String> {
        let path = NSString::from_str(path.to_str().ok_or("The path is not text")?);
        let url = NSURL::fileURLWithPath(&path);
        let number = |value: u32| NSNumber::new_u32(value);
        let [width, height] = size;
        // SAFETY: The classes, the messages and the keys are those of the documentation.
        unsafe {
            let mut error: *mut NSError = null_mut();
            let writer: Option<Retained<AnyObject>> = msg_send![
                class!(AVAssetWriter),
                assetWriterWithURL: &*url,
                fileType: AVFileTypeMPEG4,
                error: &mut error,
            ];
            let writer = writer.ok_or("macOS made no video file")?;
            let bits = number(BITS_PER_SECOND);
            let quality = NSDictionary::from_slices(&[AVVideoAverageBitRateKey], &[&*bits]);
            let (wide, tall) = (number(width), number(height));
            let settings: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(
                &[
                    AVVideoCodecKey,
                    AVVideoWidthKey,
                    AVVideoHeightKey,
                    AVVideoCompressionPropertiesKey,
                ],
                &[
                    ns_string!("avc1") as &AnyObject,
                    &*wide as &AnyObject,
                    &*tall as &AnyObject,
                    &*quality as &AnyObject,
                ],
            );
            let input: Retained<AnyObject> = msg_send![
                class!(AVAssetWriterInput),
                assetWriterInputWithMediaType: AVMediaTypeVideo,
                outputSettings: &*settings,
            ];
            let _: () = msg_send![&*input, setExpectsMediaDataInRealTime: Bool::NO];
            let none: Option<&NSDictionary<NSString, AnyObject>> = None;
            let adaptor: Retained<AnyObject> = msg_send![
                class!(AVAssetWriterInputPixelBufferAdaptor),
                assetWriterInputPixelBufferAdaptorWithAssetWriterInput: &*input,
                sourcePixelBufferAttributes: none,
            ];
            let _: () = msg_send![&*writer, addInput: &*input];
            let encoder = Self {
                writer,
                input,
                adaptor,
                size: size.map(|side| side as usize),
                count: 0,
            };
            let started: Bool = msg_send![&*encoder.writer, startWriting];
            if !started.as_bool() {
                return Err(encoder.error());
            }
            let _: () = msg_send![&*encoder.writer, startSessionAtSourceTime: at(0)];
            Ok(encoder)
        }
    }

    fn status(&self) -> isize {
        // SAFETY: The status is a number.
        unsafe { msg_send![&*self.writer, status] }
    }

    fn error(&self) -> String {
        // SAFETY: There may be no error.
        let error: Option<Retained<NSError>> = unsafe { msg_send![&*self.writer, error] };
        error.map_or_else(
            || "macOS could not write the video".to_owned(),
            |error| error.localizedDescription().to_string(),
        )
    }

    /// Adds the next frame: the brightness of all pixels, then the colours of every four.
    pub(super) fn add(&mut self, planes: &[u8]) -> Result<(), String> {
        let began = Instant::now();
        autoreleasepool(|_| {
            // SAFETY: The messages are those of the documentation, and the frame outlives them.
            unsafe {
                loop {
                    let ready: Bool = msg_send![&*self.input, isReadyForMoreMediaData];
                    if ready.as_bool() {
                        break;
                    }
                    if self.status() != WRITING || began.elapsed() > PATIENCE {
                        return Err(self.error());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                let frame = Buffer::new(planes, self.size)?;
                let pixels = frame.0.as_ptr().cast::<PixelBuffer>();
                let added: Bool = msg_send![
                    &*self.adaptor,
                    appendPixelBuffer: pixels,
                    withPresentationTime: at(self.count),
                ];
                self.count += 1;
                if added.as_bool() {
                    Ok(())
                } else {
                    Err(self.error())
                }
            }
        })
    }

    /// Writes what is left. Without this there is no video.
    pub(super) fn finish(self) -> Result<(), String> {
        let (sender, done) = channel();
        let tell = RcBlock::new(move || {
            let _ = sender.send(());
        });
        let tell: &DynBlock<dyn Fn()> = &tell;
        // SAFETY: Nothing is added after this, and the block is copied by the writer.
        unsafe {
            let _: () = msg_send![&*self.input, markAsFinished];
            let _: () = msg_send![&*self.writer, endSessionAtSourceTime: at(self.count)];
            let _: () = msg_send![&*self.writer, finishWritingWithCompletionHandler: tell];
        }
        let _ = done.recv_timeout(PATIENCE);
        if self.status() == COMPLETED {
            Ok(())
        } else {
            Err(self.error())
        }
    }
}

/// What Core Video calls a pixel buffer.
#[repr(C)]
struct PixelBuffer {
    _private: [u8; 0],
}

// SAFETY: This is how the name of the struct behind `CVPixelBufferRef` is written.
unsafe impl objc2::encode::RefEncode for PixelBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
}
