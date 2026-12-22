//! Чтение регистров процессора через подписанный драйвер PawnIO — без PawnIOLib.dll, напрямую
//! через DeviceIoControl, как это делает LibreHardwareMonitor. Драйвер сам ничего не читает:
//! в него загружают подписанный модуль, и тот пускает только к разрешённым регистрам.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::w;

/// Подписанные модули из PawnIO.Modules 0.2.12 (LGPL-2.1, см. assets/).
pub const INTEL: &[u8] = include_bytes!("../assets/IntelMSR.bin");
pub const AMD_ZEN: &[u8] = include_bytes!("../assets/AMDFamily17.bin");

const DEVICE_TYPE: u32 = 41394 << 16;
const IOCTL_LOAD_BINARY: u32 = DEVICE_TYPE | (0x821 << 2);
const IOCTL_EXECUTE_FN: u32 = DEVICE_TYPE | (0x841 << 2);
const FN_NAME_LENGTH: usize = 32;

pub struct Driver {
    handle: HANDLE,
}

// Хэндл используется только из потока-сборщика.
unsafe impl Send for Driver {}

/// Почему драйвер не открылся.
#[derive(Debug, PartialEq)]
pub enum OpenError {
    NotAdmin,
    /// Так же отвечает и установленный PawnIO, если драйвер не запущен.
    NotInstalled(u32),
    Other(String),
}

impl OpenError {
    fn from_code(code: u32) -> OpenError {
        match code {
            ERROR_ACCESS_DENIED => OpenError::NotAdmin,
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => OpenError::NotInstalled(code),
            _ => OpenError::Other(format!("cannot open the PawnIO driver, error {code}")),
        }
    }
}

impl Driver {
    pub fn open(module: &[u8]) -> Result<Driver, OpenError> {
        let handle = unsafe {
            CreateFileW(
                w!(r"\\?\GLOBALROOT\Device\PawnIO"),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(OpenError::from_code(unsafe { GetLastError() }));
        }
        let driver = Driver { handle };
        let ok = unsafe {
            DeviceIoControl(driver.handle, IOCTL_LOAD_BINARY, module.as_ptr().cast(), module.len() as u32, null_mut(), 0, null_mut(), null_mut())
        };
        if ok == 0 {
            return Err(OpenError::Other(format!("PawnIO refused its module for this CPU, error {}", unsafe { GetLastError() })));
        }
        Ok(driver)
    }

    /// Регистр того ядра, на котором выполняется поток (см. cpu::on_core).
    pub fn msr(&self, register: u32) -> Result<u64, String> {
        self.call(b"ioctl_read_msr", register as u64).map_err(|e| format!("MSR {register:#X}: {e}"))
    }

    /// Регистр внутренней сети AMD (SMN). Вызывать под мьютексом `Global\Access_PCI`.
    pub fn smn(&self, address: u32) -> Result<u32, String> {
        self.call(b"ioctl_read_smn", address as u64).map(|v| v as u32).map_err(|e| format!("SMN {address:#X}: {e}"))
    }

    fn call(&self, function: &[u8], argument: u64) -> Result<u64, String> {
        let mut input = [0u8; FN_NAME_LENGTH + 8];
        input[..function.len()].copy_from_slice(function);
        input[FN_NAME_LENGTH..].copy_from_slice(&argument.to_le_bytes());
        let mut out = [0u8; 8];
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_EXECUTE_FN,
                input.as_ptr().cast(),
                input.len() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!("error {}", unsafe { GetLastError() }));
        }
        if returned != 8 {
            return Err(format!("{returned} bytes instead of 8"));
        }
        Ok(u64::from_le_bytes(out))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_error_does_not_claim_a_missing_driver_when_rights_are_missing() {
        assert_eq!(OpenError::from_code(5), OpenError::NotAdmin);
        assert_eq!(OpenError::from_code(2), OpenError::NotInstalled(2));
        assert_eq!(OpenError::from_code(3), OpenError::NotInstalled(3));
        assert!(matches!(OpenError::from_code(1450), OpenError::Other(t) if t.contains("1450")));
    }
}
