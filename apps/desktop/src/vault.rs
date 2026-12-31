//! DPAPI is used in the current Windows user's scope, never machine scope.
use crate::library::{Host, Result};
#[cfg(windows)]
use std::{ptr, slice};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB as Blob, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
#[cfg(windows)]
use zeroize::Zeroize;

pub fn seal(h: &Host, value: &str) -> Result<Vec<u8>> {
    convert(h, value.as_bytes(), true)
}

pub fn open(h: &Host, bytes: &[u8]) -> Result<String> {
    String::from_utf8(convert(h, bytes, false)?).map_err(|_| ERROR)
}

pub fn seal_named(purpose: &str, value: &str) -> Result<Vec<u8>> {
    let binding = format!("EasyCatty/1/secret/{purpose}");
    convert_bound(&binding, value.as_bytes(), true)
}

pub fn open_named(purpose: &str, bytes: &[u8]) -> Result<String> {
    let binding = format!("EasyCatty/1/secret/{purpose}");
    String::from_utf8(convert_bound(&binding, bytes, false)?).map_err(|_| ERROR)
}

const ERROR: &str = "系统凭据不可用。请手动输入，或明确选择忘记凭据。";

fn convert(h: &Host, data: &[u8], seal: bool) -> Result<Vec<u8>> {
    let t = &h.target;
    // Bind the protected blob to this profile and verified endpoint.
    let binding = format!(
        "EasyCatty/1/{}/{}/{}/{}/{}/{}",
        h.id,
        h.identity.unwrap_or(0),
        t.host,
        t.port,
        t.pin,
        t.user
    );
    convert_bound(&binding, data, seal)
}

// Both SSH credentials and model keys must fail closed without a platform vault.
#[cfg(unix)]
fn convert_bound(_: &str, _: &[u8], _: bool) -> Result<Vec<u8>> {
    Err(ERROR)
}

#[cfg(windows)]
fn convert_bound(binding: &str, data: &[u8], seal: bool) -> Result<Vec<u8>> {
    if data.is_empty() || data.len() > 65536 {
        return Err(ERROR);
    }
    let blob = |v: &[u8]| Blob {
        cbData: v.len() as u32,
        pbData: v.as_ptr().cast_mut(),
    };
    let src = blob(data);
    let entropy = blob(binding.as_bytes());
    let mut out = Blob::default();
    let null = ptr::null();
    // SAFETY: inputs live through the calls. DPAPI allocates the output with
    // LocalAlloc; copy it, scrub the temporary buffer, then free it exactly once.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                ptr::null(),
                &entropy,
                null,
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                ptr::null_mut(),
                &entropy,
                null,
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(ERROR);
        }
        let bytes = slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = bytes.to_vec();
        bytes.zeroize();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
