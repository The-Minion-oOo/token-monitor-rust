use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(super) struct AppImage {
    pub(super) file: Option<PathBuf>,
    pub(super) scanner: PathBuf,
}

impl AppImage {
    pub(super) fn detect(exe: &Path) -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("APPDIR")?);
        let file = std::env::var_os("APPIMAGE").map(PathBuf::from);
        Self::from_paths(exe, &directory, file.as_deref())
    }

    fn from_paths(exe: &Path, directory: &Path, file: Option<&Path>) -> Option<Self> {
        if !directory.is_absolute() {
            return None;
        }
        let bin = directory.canonicalize().ok()?.join("usr/bin");
        if exe != bin.join("token-monitor-rust") {
            return None;
        }
        Some(Self {
            file: file.and_then(image_file),
            scanner: bin.join("tokscale"),
        })
    }
}

fn image_file(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }
    let mut header = [0; 11];
    File::open(&path).ok()?.read_exact(&mut header).ok()?;
    (header.starts_with(b"\x7fELF") && &header[8..] == b"AI\x02").then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_packaged_executable_and_an_executable_type_two_image_for_login() {
        let work = tempfile::tempdir().unwrap();
        let directory = work.path().join("Token Monitor.AppDir");
        let bin = directory.join("usr/bin");
        fs::create_dir_all(&bin).unwrap();
        let bin = bin.canonicalize().unwrap();
        let exe = bin.join("token-monitor-rust");
        let image = work.path().join("Token Monitor.AppImage");
        fs::write(&image, b"\x7fELF\0\0\0\0AI\x02").unwrap();

        assert!(AppImage::from_paths(&image, &directory, Some(&image)).is_none());
        let extracted = AppImage::from_paths(&exe, &directory, Some(&image)).unwrap();
        assert_eq!(extracted.scanner, bin.join("tokscale"));
        assert!(extracted.file.is_none());

        fs::set_permissions(&image, fs::Permissions::from_mode(0o755)).unwrap();
        let packaged = AppImage::from_paths(&exe, &directory, Some(&image)).unwrap();
        assert_eq!(packaged.file, Some(image.canonicalize().unwrap()));

        fs::write(&image, b"not an AppImage").unwrap();
        assert!(
            AppImage::from_paths(&exe, &directory, Some(&image))
                .unwrap()
                .file
                .is_none()
        );
    }
}
