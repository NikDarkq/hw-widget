//! Дерево устройств Windows: кто чей драйвер, где стоит и спит ли. Сами устройства эти вопросы не трогают.

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_Address, DEVPKEY_Device_BusNumber, DEVPKEY_Device_InstanceId, DEVPKEY_Device_PowerData, DEVPKEY_Device_Service,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;
use windows_sys::Win32::System::Power::PowerDeviceD0;
use windows_sys::core::GUID;

/// Пути подключённых устройств заданного вида; по такому пути устройство и открывают.
pub fn paths(kind: &GUID) -> Vec<Vec<u16>> {
    unsafe {
        let mut len = 0;
        if CM_Get_Device_Interface_List_SizeW(&mut len, kind, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(kind, std::ptr::null(), list.as_mut_ptr(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        list.split(|&u| u == 0).filter(|p| !p.is_empty()).map(|p| p.iter().copied().chain([0]).collect()).collect()
    }
}

/// Узел дерева устройств.
#[derive(Clone, Copy)]
pub struct Node(u32);

impl Node {
    pub fn of(path: &[u16]) -> Option<Node> {
        let mut id = [0u16; 512];
        let (mut kind, mut len, mut node) = (0, size_of_val(&id) as u32, 0);
        unsafe {
            (CM_Get_Device_Interface_PropertyW(path.as_ptr(), &DEVPKEY_Device_InstanceId, &mut kind, id.as_mut_ptr().cast(), &mut len, 0) == CR_SUCCESS
                && CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS)
                .then_some(Node(node))
        }
    }

    pub fn parent(self) -> Option<Node> {
        let mut node = 0;
        (unsafe { CM_Get_Parent(&mut node, self.0, 0) } == CR_SUCCESS).then_some(Node(node))
    }

    /// Имя службы-драйвера, например «storahci».
    pub fn driver(self) -> Option<String> {
        let units: Vec<u16> = self.property(&DEVPKEY_Device_Service)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&u| u != 0).collect();
        Some(String::from_utf16_lossy(&units))
    }

    /// Место на шине PCI: шина, устройство, функция.
    pub fn place(self) -> Option<(u32, u32, u32)> {
        let address = self.number(&DEVPKEY_Device_Address, 0)?;
        Some((self.number(&DEVPKEY_Device_BusNumber, 0)?, address >> 16, address & 0xFFFF))
    }

    /// Устройство не спит. Если Windows не знает — считаем, что не спит.
    pub fn is_awake(self) -> bool {
        const MOST_RECENT_STATE: usize = 4; // смещение поля в CM_POWER_DATA
        self.number(&DEVPKEY_Device_PowerData, MOST_RECENT_STATE).is_none_or(|state| state == PowerDeviceD0 as u32)
    }

    fn number(self, key: &DEVPROPKEY, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.property(key)?.get(at..at + 4)?.try_into().ok()?))
    }

    fn property(self, key: &DEVPROPKEY) -> Option<Vec<u8>> {
        let mut data = vec![0u8; 512];
        let (mut kind, mut len) = (0, data.len() as u32);
        let done = unsafe { CM_Get_DevNode_PropertyW(self.0, key, &mut kind, data.as_mut_ptr(), &mut len, 0) };
        data.truncate(len as usize);
        (done == CR_SUCCESS).then_some(data)
    }
}
