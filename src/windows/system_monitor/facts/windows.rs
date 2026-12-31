//! Apps, sensors and hardware as Windows knows them, all without the rights of an administrator.

use super::{Adapter, AdapterSensors, Device, Sensors};
use crate::system_monitor::{Process, Query};
use eframe::egui::{Color32, ColorImage};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO,
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo,
};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, SelectObject,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW,
};
use windows_sys::w;

const ICON: i32 = 48;
const MOST_NAMES: usize = 256;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) struct Apps {
    names: HashMap<String, String>,
}

/// The file a process runs, unless it is one that Windows protects or another process by now.
fn executable(process: &Process) -> Option<String> {
    let mut path = vec![0_u16; 32768];
    let mut length = path.len() as u32;
    // SAFETY: The process is closed again, and the length says how much room there is.
    let found = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process.pid);
        if handle.is_null() {
            return None;
        }
        let mut times = [FILETIME::default(); 4];
        let [created, ended, kernel, user] = &mut times;
        let same = GetProcessTimes(handle, created, ended, kernel, user) != 0
            && (u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
                == process.start;
        let found =
            same && QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) != 0;
        CloseHandle(handle);
        found
    };
    found.then(|| String::from_utf16_lossy(&path[..length as usize]))
}

/// What the file calls itself, as the Task Manager shows it.
fn description(path: &str) -> Option<String> {
    let path = wide(path);
    // SAFETY: The path ends with a zero. The parts that are found lie in `data`.
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let mut data = vec![0_u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let find = |name: *const u16| {
            let (mut value, mut length) = (null_mut::<c_void>(), 0);
            let found = VerQueryValueW(data.as_ptr().cast(), name, &mut value, &mut length) != 0;
            (found && !value.is_null()).then_some((value.cast::<u16>(), length as usize))
        };
        let mut languages = Vec::new();
        if let Some((pairs, bytes)) = find(w!("\\VarFileInfo\\Translation")) {
            for pair in 0..(bytes / 4).min(64) {
                let [language, page] = [0, 1].map(|at| pairs.add(pair * 2 + at).read_unaligned());
                languages.push(format!("{language:04x}{page:04x}"));
            }
        }
        languages.extend(["040904b0", "040904e4", "04090000"].map(str::to_owned));
        languages.iter().find_map(|language| {
            let name = wide(&format!("\\StringFileInfo\\{language}\\FileDescription"));
            let (text, length) = find(name.as_ptr())?;
            let text: Vec<u16> = (0..length)
                .map(|at| text.add(at).read_unaligned())
                .take_while(|&letter| letter != 0)
                .collect();
            let text = String::from_utf16_lossy(&text).trim().to_owned();
            (!text.is_empty()).then_some(text)
        })
    }
}

/// Windows has no folders that are apps.
pub(super) fn bundle(_: &Process) -> Option<String> {
    None
}

impl Apps {
    pub(super) fn new() -> Self {
        Self {
            names: HashMap::new(),
        }
    }

    pub(super) fn name(&mut self, process: &Process) -> Option<String> {
        let path = executable(process)?;
        if let Some(name) = self.names.get(&path) {
            return Some(name.clone());
        }
        let name = description(&path).or_else(|| {
            let stem = Path::new(&path).file_stem()?;
            Some(stem.to_string_lossy().into_owned())
        })?;
        if self.names.len() >= MOST_NAMES {
            self.names.clear();
        }
        self.names.insert(path, name.clone());
        Some(name)
    }

    pub(super) fn icon_key(&self, process: &Process) -> Option<String> {
        executable(process)
    }

    pub(super) fn icon(&self, path: &str) -> Option<ColorImage> {
        // The function takes a path of this length and no other.
        let mut name = [0_u16; 260];
        let path = wide(path);
        name.get_mut(..path.len())?.copy_from_slice(&path);
        let mut icon: HICON = null_mut();
        // SAFETY: There is room for one icon, which is given back.
        unsafe {
            let found =
                PrivateExtractIconsW(name.as_ptr(), 0, ICON, ICON, &mut icon, null_mut(), 1, 0);
            if found != 1 || icon.is_null() {
                return None;
            }
            let image = draw(icon);
            DestroyIcon(icon);
            image
        }
    }
}

/// Draws an icon on black and on white. What differs between them is how much shows through.
///
/// # Safety
///
/// The icon has to be one.
unsafe fn draw(icon: HICON) -> Option<ColorImage> {
    let side = ICON as usize;
    let about = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON,
            // The first row is the highest one.
            biHeight: -ICON,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: The picture has a side of `ICON` with 4 bytes for each pixel.
    unsafe {
        let canvas = CreateCompatibleDC(null_mut());
        let mut pixels = null_mut();
        let picture = CreateDIBSection(canvas, &about, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if canvas.is_null() || picture.is_null() || pixels.is_null() {
            DeleteDC(canvas);
            return None;
        }
        let before = SelectObject(canvas, picture);
        let on = |ground: u8| {
            let bytes = side * side * 4;
            pixels.cast::<u8>().write_bytes(ground, bytes);
            DrawIconEx(canvas, 0, 0, icon, ICON, ICON, 0, null_mut(), DI_NORMAL);
            std::slice::from_raw_parts(pixels.cast::<[u8; 4]>(), side * side).to_vec()
        };
        let (black, white) = (on(0), on(255));
        SelectObject(canvas, before);
        DeleteObject(picture);
        DeleteDC(canvas);
        let pixels = black.into_iter().zip(white).map(|(black, white)| {
            let [b, g, r, _] = black;
            let through = (0..3)
                .map(|part| white[part].saturating_sub(black[part]))
                .max();
            let alpha = 255 - through.unwrap_or_default();
            // On black the colours already have as much strength as they cover.
            let [r, g, b] = [r, g, b].map(|part| part.min(alpha));
            Color32::from_rgba_premultiplied(r, g, b, alpha)
        });
        Some(ColorImage::new([side, side], pixels.collect()))
    }
}

/// Asks about one adapter: the question, how long the answer is, and what to put in first.
type Ask<'a> = &'a dyn Fn(i32, usize) -> Option<Vec<u8>>;

fn adapters(mut visit: impl FnMut(String, Ask)) {
    // SAFETY: The first call asks how many there are. Each adapter is closed after its turn.
    unsafe {
        let mut all = D3DKMT_ENUMADAPTERS2::default();
        if D3DKMTEnumAdapters2(&mut all) != 0 {
            return;
        }
        let mut list = vec![D3DKMT_ADAPTERINFO::default(); all.NumAdapters.min(64) as usize];
        all.NumAdapters = list.len() as u32;
        all.pAdapters = list.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut all) != 0 {
            return;
        }
        list.truncate(all.NumAdapters as usize);
        for adapter in list {
            let luid = adapter.AdapterLuid;
            let id = format!("0x{:08x}_0x{:08x}", luid.HighPart as u32, luid.LowPart);
            let ask = |question: i32, length: usize| {
                let mut answer = vec![0_u8; length];
                let mut query = D3DKMT_QUERYADAPTERINFO {
                    hAdapter: adapter.hAdapter,
                    Type: question,
                    pPrivateDriverData: answer.as_mut_ptr().cast(),
                    PrivateDriverDataSize: length as u32,
                };
                (D3DKMTQueryAdapterInfo(&mut query) == 0).then_some(answer)
            };
            visit(id, &ask);
            let close = D3DKMT_CLOSEADAPTER {
                hAdapter: adapter.hAdapter,
            };
            D3DKMTCloseAdapter(&close);
        }
    }
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().expect("eight bytes"))
}

fn graphics() -> Vec<Adapter> {
    const SEGMENT_SIZES: i32 = 3;
    const REGISTRY: i32 = 8;
    const KIND: i32 = 15;
    let mut found = Vec::new();
    adapters(|id, ask| {
        let flags = ask(KIND, 4).map_or(0, |data| u32_at(&data, 0));
        // One that only exists in software draws nothing worth watching.
        if flags & 4 != 0 {
            return;
        }
        let Some(registry) = ask(REGISTRY, 2080) else {
            return;
        };
        let name: Vec<u16> = registry[..520]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|letter| u16::from_le_bytes(*letter))
            .take_while(|&letter| letter != 0)
            .collect();
        let name = String::from_utf16_lossy(&name).trim().to_owned();
        if name.is_empty() {
            return;
        }
        let memory = ask(SEGMENT_SIZES, 24);
        let size = |at| memory.as_ref().map(|data| u64_at(data, at) as f64);
        found.push(Adapter {
            id,
            name,
            integrated: match flags & 48 {
                0 => None,
                kind => Some(kind & 32 != 0),
            },
            memory: size(0),
            shared: size(16),
        });
    });
    found
}

/// What the kernel knows about the graphics cards. Asking doesn't wake a sleeping one, but its
/// temperature is an old one then.
fn graphics_sensors() -> Vec<AdapterSensors> {
    const NODE: i32 = 61;
    const ADAPTER: i32 = 62;
    const LIMITS: i32 = 63;
    let mut found = Vec::new();
    adapters(|id, ask| {
        let limits = ask(LIMITS, 40);
        // Neither a fan nor a temperature.
        if limits.is_none_or(|limits| u32_at(&limits, 28) == 0 && u32_at(&limits, 24) == 0) {
            return;
        }
        let (Some(node), Some(adapter)) = (ask(NODE, 56), ask(ADAPTER, 64)) else {
            return;
        };
        let known = |value: f64| (value > 0.0).then_some(value);
        let asleep = u64_at(&node, 16) == 0;
        found.push(if asleep {
            AdapterSensors {
                id,
                asleep,
                ..AdapterSensors::default()
            }
        } else {
            AdapterSensors {
                id,
                asleep,
                celsius: known(f64::from(u32_at(&adapter, 56)) / 10.0),
                megahertz: known(u64_at(&node, 8) as f64 / 1e6),
                fan: known(f64::from(u32_at(&adapter, 48))),
                watts: None,
            }
        });
    });
    found
}

/// The temperature of the processor needs a driver, so Windows tells none.
pub(super) struct SensorReader {
    query: Option<Query<3>>,
}

impl SensorReader {
    pub(super) fn new() -> Self {
        Self {
            query: Query::new([
                w!("\\Energy Meter(*)\\Power"),
                w!("\\Processor Information(_Total)\\% Processor Performance"),
                w!("\\Processor Information(_Total)\\Processor Frequency"),
            ]),
        }
    }

    pub(super) fn read(&mut self) -> Option<Sensors> {
        let mut watts = None;
        let mut clock = [None; 2];
        if let Some(query) = &mut self.query {
            query.sample(|index, name, value| {
                if index > 0 {
                    clock[index - 1] = Some(value);
                } else if is_package(&String::from_utf16_lossy(name)) {
                    *watts.get_or_insert(0.0) += value / 1000.0;
                }
            });
        }
        let [percent, megahertz] = clock;
        let gpus = graphics_sensors();
        Some(Sensors {
            cpu_watts: watts.filter(|watts| *watts > 0.0),
            cpu_gigahertz: percent
                .zip(megahertz)
                .map(|(percent, megahertz)| percent * megahertz / 1e5)
                .filter(|gigahertz| *gigahertz > 0.0),
            gpu_celsius: gpus.iter().filter_map(|gpu| gpu.celsius).reduce(f64::max),
            gpus,
            ..Sensors::default()
        })
    }
}

/// A meter for a whole processor, such as `RAPL_Package0_PKG`.
fn is_package(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let number = name
        .strip_prefix("rapl_package")
        .and_then(|rest| rest.strip_suffix("_pkg"));
    number.is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

pub(super) fn device() -> Device {
    let (system, build) = crate::this_system::release();
    let home = std::env::home_dir().unwrap_or_default();
    let home = wide(&home.to_string_lossy());
    let (mut free, mut total) = (0, 0);
    // SAFETY: The path ends with a zero.
    let known = unsafe { GetDiskFreeSpaceExW(home.as_ptr(), &mut free, &mut total, null_mut()) };
    Device {
        system,
        build,
        processor: crate::this_system::processor(),
        gpus: Some(graphics()).filter(|gpus| !gpus.is_empty()),
        // SAFETY: It only answers.
        uptime: unsafe { GetTickCount64() } as f64 / 1000.0,
        storage: (known != 0 && total > 0).then_some([total as f64, free as f64]),
        ..Device::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_meter_of_a_whole_processor_counts() {
        assert!(is_package("RAPL_Package0_PKG"));
        for name in ["RAPL_Package0_PP0", "RAPL_Package_PKG", "_Total"] {
            assert!(!is_package(name), "{name}");
        }
    }
}
