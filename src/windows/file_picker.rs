use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::Win32::UI::Shell::{
    BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, GPFIDL_DEFAULT,
    SHBrowseForFolderW, SHGetPathFromIDListEx,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(crate) fn choose(
    owner: HWND,
    title: &str,
    filter_name: &str,
    pattern: &str,
) -> Option<PathBuf> {
    ask(owner, title, "", [filter_name, pattern], None)
}

/// Asks for a file, in front of the window whose button was pressed.
pub(crate) fn open(title: &str, filter_name: &str, pattern: &str) -> Option<PathBuf> {
    choose(unsafe { GetActiveWindow() }, title, filter_name, pattern)
}

/// Asks where to save a file, and first shows the folder of downloads. `kind` is the name, the
/// pattern and the extension of such files.
pub(crate) fn save(
    title: &str,
    name: &str,
    [kind, pattern, extension]: [&str; 3],
) -> Option<PathBuf> {
    // The window whose button was pressed.
    let owner = unsafe { GetActiveWindow() };
    ask(owner, title, name, [kind, pattern], Some(extension))
}

/// Opens the dialog, which saves when there is an `extension` to add.
fn ask(
    owner: HWND,
    title: &str,
    name: &str,
    [filter_name, pattern]: [&str; 2],
    extension: Option<&str>,
) -> Option<PathBuf> {
    let title = wide(title);
    let filter = [wide(filter_name), wide(pattern), vec![0]].concat();
    let extension = extension.map(wide);
    let folder = extension.as_ref().and_then(|_| {
        let downloads = &windows_sys::Win32::UI::Shell::FOLDERID_Downloads;
        crate::usage::known_folder(downloads)
    });
    let folder: Option<Vec<u16>> =
        folder.map(|folder| folder.as_os_str().encode_wide().chain([0]).collect());
    let start = |text: &Option<Vec<u16>>| text.as_ref().map_or(std::ptr::null(), Vec::as_ptr);
    let mut path = wide(name);
    path.resize(32_768, 0);
    let flags = if extension.is_some() {
        OFN_OVERWRITEPROMPT
    } else {
        OFN_FILEMUSTEXIST
    };
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrInitialDir: start(&folder),
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: start(&extension),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | flags,
        ..Default::default()
    };
    // The path buffer and the terminated texts live through this modal call.
    let chosen = unsafe {
        if extension.is_some() {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if chosen == 0 {
        return None;
    }
    let end = path.iter().position(|unit| *unit == 0)?;
    Some(PathBuf::from(OsString::from_wide(&path[..end])))
}

/// `title` is the instruction inside the Windows dialog.
pub(crate) fn folder(owner: HWND, title: &str) -> Result<Option<PathBuf>, &'static str> {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut display = [0_u16; 260];
    let mut path = vec![0_u16; 32_768];
    let info = BROWSEINFOW {
        hwndOwner: owner,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_NEWDIALOGSTYLE | BIF_RETURNONLYFSDIRS | BIF_EDITBOX,
        ..Default::default()
    };
    // Use STA on the owning window's thread. Shell owns the PIDL allocation
    // until we free it, and the dialog only borrows the buffers during the call.
    unsafe {
        if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Could not open the folder picker.");
        }
        let item = SHBrowseForFolderW(&info);
        let decoded = !item.is_null()
            && SHGetPathFromIDListEx(item, path.as_mut_ptr(), path.len() as u32, GPFIDL_DEFAULT)
                != 0;
        if !item.is_null() {
            CoTaskMemFree(item.cast());
        }
        CoUninitialize();
        if item.is_null() {
            return Ok(None);
        }
        if !decoded {
            return Err("Choose a folder with a Windows file path.");
        }
    }
    let length = path
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(path.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..length]))))
}
