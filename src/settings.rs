//! Настройки в реестре пользователя (HKCU) и чтение настроек самой Windows.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_ANY, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

/// Ключ виджета. Его же удаляет деинсталлятор (installer/hw-widget.iss).
pub const KEY: &str = r"Software\hw-widget";

pub fn read_bytes(key: &str, name: &str) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let mut len = 0u32;
    let get = |buf: *mut u8, len: &mut u32| unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_ANY, null_mut(), buf.cast(), len) == ERROR_SUCCESS
    };
    if !get(null_mut(), &mut len) {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if !get(buf.as_mut_ptr(), &mut len) {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

pub fn read_u32(key: &str, name: &str) -> Option<u32> {
    Some(u32::from_le_bytes(read_bytes(key, name)?.try_into().ok()?))
}

/// Строка или список строк (REG_MULTI_SZ): части разделены нулями.
pub fn read_strings(key: &str, name: &str) -> Vec<String> {
    let bytes = read_bytes(key, name).unwrap_or_default();
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    units.split(|&u| u == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

pub fn write_u32(name: &str, v: u32) {
    write(KEY, name, REG_DWORD, &v.to_le_bytes());
}

pub fn write_string(key: &str, name: &str, v: &str) {
    let bytes: Vec<u8> = wide(v).iter().flat_map(|u| u.to_le_bytes()).collect();
    write(key, name, REG_SZ, &bytes);
}

fn write(key: &str, name: &str, kind: u32, data: &[u8]) {
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), kind, data.as_ptr().cast(), data.len() as u32)
    };
}

pub fn delete(key: &str, name: &str) {
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr()) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
