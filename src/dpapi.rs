use std::{io, ptr, slice};
use windows_sys::Win32::Foundation::{ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, LocalFree};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
    CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

pub fn protect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    transform(bytes, scope, true)
}

pub fn unprotect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    transform(bytes, scope, false)
}

/// Windows has the key and never asks the user, so there is nothing to wait for or to forget.
pub fn unlock(_create: bool) -> io::Result<()> {
    Ok(())
}

pub fn is_open() -> bool {
    true
}

pub fn ask_again() {}

/// Whether nobody can open this again. After any other error it may open later.
pub fn is_damage(error: &io::Error) -> bool {
    let code = error.raw_os_error().map(|code| code as u32);
    matches!(code, Some(ERROR_INVALID_DATA | ERROR_INVALID_PARAMETER))
}

/// Fills `bytes` from the random number generator of Windows.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // The system RNG accepts a null algorithm handle in this mode.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            length,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(io::Error::other("Windows returned no random bytes"));
    }
    Ok(())
}

fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn transform(bytes: &[u8], scope: Option<&[u8]>, protect: bool) -> io::Result<Vec<u8>> {
    let input = blob(bytes)?;
    let entropy = scope.map(blob).transpose()?;
    let entropy = entropy.as_ref().map_or(ptr::null(), ptr::from_ref);
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    // The optional scope must match on protect and unprotect. DPAPI reads both
    // inputs and allocates the output, which belongs to the current Windows user.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let data = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = data.to_vec();
        if !protect {
            for byte in data {
                ptr::write_volatile(byte, 0);
            }
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
