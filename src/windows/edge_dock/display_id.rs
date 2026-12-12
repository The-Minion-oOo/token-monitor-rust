use std::collections::{BTreeMap, BTreeSet};
use std::ptr::null_mut;
use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};

pub(super) fn active_targets() -> BTreeMap<String, BTreeSet<String>> {
    let mut paths_count = 0;
    let mut modes_count = 0;
    for _ in 0..2 {
        let result = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths_count, &mut modes_count)
        };
        if result != ERROR_SUCCESS {
            break;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes_count as usize];
        let result = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths_count,
                paths.as_mut_ptr(),
                &mut modes_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if result != ERROR_SUCCESS {
            break;
        }
        paths.truncate(paths_count as usize);
        let mut targets = BTreeMap::<_, BTreeSet<_>>::new();
        for (source, target) in paths.iter().filter_map(device_names) {
            targets.entry(source).or_default().insert(target);
        }
        return targets;
    }
    BTreeMap::new()
}

fn device_names(path: &DISPLAYCONFIG_PATH_INFO) -> Option<(String, String)> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // Both packets start with the header and provide the full packet size as
    // required by DisplayConfigGetDeviceInfo for their respective types.
    if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0
        || unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } != 0
    {
        return None;
    }
    let name = wide_name(&source.viewGdiDeviceName);
    let id = wide_name(&target.monitorDevicePath);
    (!name.is_empty() && !id.is_empty()).then_some((name, id))
}

pub(super) fn wide_name(value: &[u16]) -> String {
    let len = value
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len])
}
