//! Video encoders on Linux. GStreamer is part of nearly every desktop, and which of its encoders
//! there are differs. It is looked for only when a video is made.

use super::{BITS_PER_SECOND, FPS, Kind};
use libloading::{Library, Symbol};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{ErrorKind, PipeReader, PipeWriter, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

type Object = *mut c_void;

const PLAYING: c_int = 4;
const NULL: c_int = 1;
const FAILED: c_int = 0;
const END: c_int = 1;
const ERROR: c_int = 2;
const MILLISECOND: u64 = 1_000_000;
/// An encoder that takes nothing for this long has stopped.
const PATIENCE: Duration = Duration::from_secs(30);

/// The elements that make a video, the parts that have to be there, and the kind of file.
struct Way {
    parts: &'static [&'static str],
    encode: &'static str,
    kind: Kind,
}

const MP4: Kind = Kind {
    name: "MP4 Video",
    extension: "mp4",
};
const WEBM: Kind = Kind {
    name: "WebM Video",
    extension: "webm",
};

/// The best comes first. `BITS` and `KBITS` are how much a second takes.
const WAYS: [Way; 4] = [
    Way {
        parts: &["x264enc", "h264parse", "mp4mux"],
        encode: "x264enc bitrate=KBITS speed-preset=veryfast ! video/x-h264,profile=high \
                 ! h264parse ! mp4mux faststart=true",
        kind: MP4,
    },
    Way {
        parts: &["openh264enc", "h264parse", "mp4mux"],
        encode: "openh264enc bitrate=BITS ! h264parse ! mp4mux faststart=true",
        kind: MP4,
    },
    Way {
        parts: &["vp9enc", "webmmux"],
        encode: "vp9enc target-bitrate=BITS deadline=1 cpu-used=8 threads=8 ! webmmux",
        kind: WEBM,
    },
    Way {
        parts: &["vp8enc", "webmmux"],
        encode: "vp8enc target-bitrate=BITS deadline=1 cpu-used=8 threads=8 ! webmmux",
        kind: WEBM,
    },
];

struct Gst(Library);

impl Gst {
    fn new() -> Result<Self, String> {
        // SAFETY: Loading GStreamer runs nothing but its own start, which may happen again.
        unsafe {
            let library = Library::new("libgstreamer-1.0.so.0");
            let gst = Self(library.map_err(|_| "GStreamer is not installed")?);
            type Init = unsafe extern "C" fn(*mut c_int, Object, *mut Object) -> c_int;
            let init: Symbol<Init> = gst.function(c"gst_init_check")?;
            if init(null_mut(), null_mut(), null_mut()) == 0 {
                return Err("GStreamer did not start".into());
            }
            // Its libraries don't expect to be unloaded.
            std::mem::forget(Library::new("libgstreamer-1.0.so.0"));
            Ok(gst)
        }
    }

    /// # Safety
    ///
    /// `F` has to be the type of that function.
    unsafe fn function<F>(&self, name: &CStr) -> Result<Symbol<'_, F>, String> {
        let found = unsafe { self.0.get(name.to_bytes_with_nul()) };
        found.map_err(|error| error.to_string())
    }

    fn has(&self, part: &str) -> bool {
        type Find = unsafe extern "C" fn(*const c_char) -> Object;
        let Ok(name) = CString::new(part) else {
            return false;
        };
        // SAFETY: The type is that of the documentation, and the name ends with a zero.
        unsafe {
            let Ok(find) = self.function::<Find>(c"gst_element_factory_find") else {
                return false;
            };
            let found = find(name.as_ptr());
            self.release(found);
            !found.is_null()
        }
    }

    fn way(&self) -> Result<&'static Way, String> {
        let always = ["fdsrc", "rawvideoparse", "videoconvert", "filesink"];
        if !always.iter().all(|part| self.has(part)) {
            return Err("GStreamer lacks its base plugins".into());
        }
        let mut ways = WAYS.iter();
        ways.find(|way| way.parts.iter().all(|part| self.has(part)))
            .ok_or_else(|| "GStreamer has no video encoder".into())
    }

    /// Gives back an object, if there is one.
    fn release(&self, object: Object) {
        type Release = unsafe extern "C" fn(Object);
        if object.is_null() {
            return;
        }
        // SAFETY: The caller owned the object and doesn't use it any more.
        unsafe {
            if let Ok(release) = self.function::<Release>(c"gst_object_unref") {
                release(object);
            }
        }
    }

    fn set(&self, pipeline: Object, state: c_int) -> c_int {
        type Set = unsafe extern "C" fn(Object, c_int) -> c_int;
        // SAFETY: The type is that of the documentation, and the pipeline is alive.
        unsafe {
            let set = self.function::<Set>(c"gst_element_set_state");
            set.map_or(FAILED, |set| set(pipeline, state))
        }
    }

    /// Whether one of these messages came within the time.
    fn hears(&self, bus: Object, messages: c_int, wait: u64) -> bool {
        type Pop = unsafe extern "C" fn(Object, u64, c_int) -> Object;
        type Release = unsafe extern "C" fn(Object);
        // SAFETY: The types are those of the documentation, and the message is given back.
        unsafe {
            let Ok(pop) = self.function::<Pop>(c"gst_bus_timed_pop_filtered") else {
                return false;
            };
            let message = pop(bus, wait, messages);
            if message.is_null() {
                return false;
            }
            if let Ok(release) = self.function::<Release>(c"gst_mini_object_unref") {
                release(message);
            }
            true
        }
    }
}

pub(super) fn kind() -> Result<Kind, String> {
    Ok(Gst::new()?.way()?.kind)
}

/// The frames go through a pipe to the elements that make a file of them.
pub(super) struct Encoder {
    frames: Option<PipeWriter>,
    _taken: PipeReader,
    pipeline: Object,
    bus: Object,
    gst: Gst,
}

/// What starts the elements, for `size` and with the frames from `source`.
fn description(way: &Way, path: &str, [width, height]: [u32; 2], source: c_int) -> String {
    let kilobits = (BITS_PER_SECOND / 1000).to_string();
    let encode = way
        .encode
        .replace("KBITS", &kilobits)
        .replace("BITS", &BITS_PER_SECOND.to_string());
    let path = path.replace('\\', "\\\\").replace('"', "\\\"");
    let length = width * height * 3 / 2;
    format!(
        "fdsrc fd={source} blocksize={length} ! rawvideoparse format=nv12 width={width} \
         height={height} framerate={FPS}/1 ! videoconvert ! {encode} ! filesink location=\"{path}\""
    )
}

impl Encoder {
    pub(super) fn new(path: &Path, size: [u32; 2]) -> Result<Self, String> {
        type Parse = unsafe extern "C" fn(*const c_char, *mut Object) -> Object;
        type Bus = unsafe extern "C" fn(Object) -> Object;
        let text = |error: std::io::Error| error.to_string();
        let gst = Gst::new()?;
        let way = gst.way()?;
        let (reader, frames) = std::io::pipe().map_err(text)?;
        let flags = fcntl_getfl(&frames).map_err(|error| text(error.into()))?;
        fcntl_setfl(&frames, flags | OFlags::NONBLOCK).map_err(|error| text(error.into()))?;
        let path = path.to_str().ok_or("The path is not text")?;
        let words = description(way, path, size, reader.as_raw_fd());
        let words = CString::new(words).map_err(|error| error.to_string())?;
        // SAFETY: The types are those of the documentation, and the words end with a zero.
        let (pipeline, bus) = unsafe {
            let parse: Symbol<Parse> = gst.function(c"gst_parse_launch")?;
            let bus: Symbol<Bus> = gst.function(c"gst_element_get_bus")?;
            let mut error = null_mut();
            let pipeline = parse(words.as_ptr(), &mut error);
            if pipeline.is_null() {
                return Err("GStreamer can't make this video".into());
            }
            (pipeline, bus(pipeline))
        };
        let encoder = Self {
            frames: Some(frames),
            _taken: reader,
            pipeline,
            bus,
            gst,
        };
        if encoder.gst.set(pipeline, PLAYING) == FAILED {
            return Err("GStreamer did not begin the video".into());
        }
        Ok(encoder)
    }

    /// Adds the next frame: the brightness of all pixels, then the colours of every four.
    pub(super) fn add(&mut self, mut planes: &[u8]) -> Result<(), String> {
        let Some(frames) = &mut self.frames else {
            return Err("The video is finished".into());
        };
        let mut last = Instant::now();
        while !planes.is_empty() {
            match frames.write(planes) {
                Ok(written) => {
                    planes = &planes[written..];
                    last = Instant::now();
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => (),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if self.gst.hears(self.bus, ERROR, 0) {
                        return Err("GStreamer could not go on with the video".into());
                    }
                    if last.elapsed() > PATIENCE {
                        return Err("GStreamer stopped taking frames".into());
                    }
                    let wait = Timespec {
                        tv_sec: 0,
                        tv_nsec: 200_000_000,
                    };
                    let room = PollFd::new(&*frames, PollFlags::OUT);
                    let _ = poll(&mut [room], Some(&wait));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }

    /// Writes what is left. Without this there is no video.
    pub(super) fn finish(mut self) -> Result<(), String> {
        self.frames = None;
        let began = Instant::now();
        while began.elapsed() < PATIENCE {
            if self.gst.hears(self.bus, END, 100 * MILLISECOND) {
                return Ok(());
            }
            if self.gst.hears(self.bus, ERROR, 0) {
                break;
            }
        }
        Err("GStreamer could not finish the video".into())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.frames = None;
        self.gst.set(self.pipeline, NULL);
        self.gst.release(self.bus);
        self.gst.release(self.pipeline);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_way_says_how_much_a_second_takes() {
        for way in &WAYS {
            let words = description(way, "/tmp/a \"b\".mp4", [1080, 1350], 7);
            assert!(!words.contains("BITS"), "{words}");
            assert!(words.contains("bitrate=10000"), "{words}");
            assert!(words.contains("fd=7 blocksize=2187000 "), "{words}");
            assert!(
                words.ends_with("location=\"/tmp/a \\\"b\\\".mp4\""),
                "{words}"
            );
            assert!(way.parts.iter().all(|part| words.contains(part)));
        }
    }
}
