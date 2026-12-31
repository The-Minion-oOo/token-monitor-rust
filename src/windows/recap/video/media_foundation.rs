//! The video encoder that Windows comes with. An edition without it has none of these libraries,
//! so they are looked for only when a video is made.

use super::{BITS_PER_SECOND, FPS, Kind};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HRESULT, Interface, PCWSTR};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::core::{PCSTR, PCWSTR as Name};
use windows_sys::{s, w};

/// Windows counts time in tenths of a microsecond.
const SECOND: i64 = 10_000_000;

type Made = *mut *mut c_void;
type Create = unsafe extern "system" fn(Made) -> HRESULT;
type CreateSized = unsafe extern "system" fn(u32, Made) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(Made, u32) -> HRESULT;
type CreateWriter = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, Made) -> HRESULT;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;

fn text(error: windows::core::Error) -> String {
    error.to_string()
}

fn library(name: Name) -> Result<HMODULE, String> {
    // SAFETY: The name ends with a zero, and only the folder of Windows is searched.
    let module =
        unsafe { LoadLibraryExW(name, std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        Err("Windows has no video encoder here".into())
    } else {
        Ok(module)
    }
}

/// # Safety
///
/// `F` has to be the type of that function.
unsafe fn function<F: Copy>(module: HMODULE, name: PCSTR) -> Result<F, String> {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    let found = unsafe { GetProcAddress(module, name) };
    let found = found.ok_or("Windows has another video encoder")?;
    Ok(unsafe { std::mem::transmute_copy(&found) })
}

/// Takes over what a function of Windows made.
///
/// # Safety
///
/// `make` has to give an object of this interface, or an error.
unsafe fn made<T: Interface>(make: impl FnOnce(Made) -> HRESULT) -> Result<T, String> {
    let mut object = std::ptr::null_mut();
    make(&mut object).ok().map_err(text)?;
    if object.is_null() {
        return Err("Windows made nothing".into());
    }
    Ok(unsafe { T::from_raw(object) })
}

struct Library {
    media_type: Create,
    sample: Create,
    buffer: CreateSized,
    attributes: CreateAttributes,
    writer: CreateWriter,
    shutdown: Shutdown,
}

impl Library {
    fn new() -> Result<Self, String> {
        let platform = library(w!("mfplat.dll"))?;
        let writing = library(w!("mfreadwrite.dll"))?;
        // SAFETY: The types are those of the documentation. COM is ended in `drop`.
        unsafe {
            let startup: Startup = function(platform, s!("MFStartup"))?;
            let library = Self {
                media_type: function(platform, s!("MFCreateMediaType"))?,
                sample: function(platform, s!("MFCreateSample"))?,
                buffer: function(platform, s!("MFCreateMemoryBuffer"))?,
                attributes: function(platform, s!("MFCreateAttributes"))?,
                writer: function(writing, s!("MFCreateSinkWriterFromURL"))?,
                shutdown: function(platform, s!("MFShutdown"))?,
            };
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(text)?;
            if let Err(error) = startup(MF_VERSION, MFSTARTUP_LITE).ok() {
                std::mem::forget(library);
                CoUninitialize();
                return Err(text(error));
            }
            Ok(library)
        }
    }

    /// A kind of picture: its format, its size and its colours.
    fn kind(&self, format: &GUID, [width, height]: [u32; 2]) -> Result<IMFMediaType, String> {
        let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
        // SAFETY: The function makes a media type.
        let kind: IMFMediaType = unsafe { made(|out| (self.media_type)(out)) }?;
        let numbers = [
            (MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0),
            (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
            (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
            (MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
            (MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
        ];
        let pairs = [
            (MF_MT_FRAME_SIZE, pair(width, height)),
            (MF_MT_FRAME_RATE, pair(FPS, 1)),
            (MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1)),
        ];
        // SAFETY: The keys and the values are only read.
        unsafe {
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(text)?;
            kind.SetGUID(&MF_MT_SUBTYPE, format).map_err(text)?;
            for (key, value) in numbers {
                kind.SetUINT32(&key, value as u32).map_err(text)?;
            }
            for (key, value) in pairs {
                kind.SetUINT64(&key, value).map_err(text)?;
            }
        }
        Ok(kind)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: Everything made with it is gone, and both were started in `new`.
        unsafe {
            let _ = (self.shutdown)();
            CoUninitialize();
        }
    }
}

pub(super) fn kind() -> Result<Kind, String> {
    Ok(Kind {
        name: "MP4 Video",
        extension: "mp4",
    })
}

pub(super) struct Encoder {
    writer: IMFSinkWriter,
    stream: u32,
    count: i64,
    library: Library,
}

impl Encoder {
    pub(super) fn new(path: &Path, size: [u32; 2]) -> Result<Self, String> {
        let library = Library::new()?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: The path ends with a zero, and each object is of the kind its function makes.
        unsafe {
            let about: IMFAttributes = made(|out| (library.attributes)(out, 1))?;
            about
                .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
                .map_err(text)?;
            let writer: IMFSinkWriter = made(|out| {
                (library.writer)(
                    PCWSTR(path.as_ptr()),
                    std::ptr::null_mut(),
                    about.as_raw(),
                    out,
                )
            })?;
            let video = library.kind(&MFVideoFormat_H264, size)?;
            video
                .SetUINT32(&MF_MT_AVG_BITRATE, BITS_PER_SECOND)
                .map_err(text)?;
            video
                .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                .map_err(text)?;
            let stream = writer.AddStream(&video).map_err(text)?;
            let frames = library.kind(&MFVideoFormat_NV12, size)?;
            writer
                .SetInputMediaType(stream, &frames, None)
                .map_err(text)?;
            writer.BeginWriting().map_err(text)?;
            Ok(Self {
                writer,
                stream,
                count: 0,
                library,
            })
        }
    }

    /// Adds the next frame: the brightness of all pixels, then the colours of every four.
    pub(super) fn add(&mut self, planes: &[u8]) -> Result<(), String> {
        let at = |count: i64| count * SECOND / i64::from(FPS);
        let length = planes.len() as u32;
        // SAFETY: The buffer has room for `length` bytes while it is locked.
        unsafe {
            let buffer: IMFMediaBuffer = made(|out| (self.library.buffer)(length, out))?;
            let mut room = std::ptr::null_mut();
            buffer.Lock(&mut room, None, None).map_err(text)?;
            room.copy_from_nonoverlapping(planes.as_ptr(), planes.len());
            buffer.Unlock().map_err(text)?;
            buffer.SetCurrentLength(length).map_err(text)?;
            let sample: IMFSample = made(|out| (self.library.sample)(out))?;
            sample.AddBuffer(&buffer).map_err(text)?;
            let start = at(self.count);
            self.count += 1;
            sample.SetSampleTime(start).map_err(text)?;
            sample
                .SetSampleDuration(at(self.count) - start)
                .map_err(text)?;
            self.writer.WriteSample(self.stream, &sample).map_err(text)
        }
    }

    /// Writes what is left. Without this there is no video.
    pub(super) fn finish(self) -> Result<(), String> {
        // SAFETY: Nothing is written after this.
        unsafe { self.writer.Finalize() }.map_err(text)
    }
}
