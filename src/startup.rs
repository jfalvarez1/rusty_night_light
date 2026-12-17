//! Start with Windows, through the current user's Run key only.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

use crate::tray::wide;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("NightLight");

fn installed() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let len = (bytes as usize / 2).saturating_sub(1);
    (found == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..len]))
}

pub fn install() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the exe: {e}"))?;
    let command = format!("\"{}\"", exe.display());
    let data = wide(&command);
    let bytes = size_of_val(&data[..]) as u32;
    let status = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(data.as_ptr().cast()), bytes)
    };
    if status != ERROR_SUCCESS {
        return Err(format!("could not write the Run key: {}", status.to_hresult().message()));
    }
    if installed().as_deref() != Some(command.as_str()) {
        return Err("the Run key did not keep the new value".into());
    }
    Ok(format!("Night Light will start when you sign in: {command}"))
}

pub fn remove() -> Result<String, String> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) } {
        ERROR_SUCCESS => Ok("Night Light will no longer start when you sign in.".into()),
        ERROR_FILE_NOT_FOUND => Ok("Night Light was not set to start when you sign in.".into()),
        e => Err(format!("could not change the Run key: {}", e.to_hresult().message())),
    }
}
