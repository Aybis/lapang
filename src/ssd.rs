//! NVMe SMART health, read through IOKit's NVMe SMART user client (no root, no smartctl).
//! Layout of the interface follows smartmontools' `os_darwin`.

use core_foundation_sys::base::{CFAllocatorRef, CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::CFMutableDictionaryRef;
use core_foundation_sys::string::{CFStringCreateWithCString, CFStringRef, kCFStringEncodingUTF8};
use core_foundation_sys::uuid::{
    CFUUIDBytes, CFUUIDGetConstantUUIDWithBytes, CFUUIDGetUUIDBytes, CFUUIDRef,
};
use std::ffi::{c_char, c_void};
use std::ptr::{null, null_mut};

#[derive(Debug, Clone, Default)]
pub struct Drive {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub health: Health,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    pub critical_warning: u8,
    pub temperature_c: i32,
    pub spare: u8,
    pub spare_threshold: u8,
    pub used_percent: u8,
    pub bytes_read: u128,
    pub bytes_written: u128,
    pub power_cycles: u128,
    pub power_on_hours: u128,
    pub unsafe_shutdowns: u128,
    pub media_errors: u128,
    pub error_log_entries: u128,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Good,
    Worn,
    Warning,
}

impl Health {
    /// Remaining life, the figure CrystalDiskInfo shows next to "Good".
    pub fn percent(&self) -> u8 {
        100u8.saturating_sub(self.used_percent)
    }

    pub fn verdict(&self) -> Verdict {
        if self.critical_warning != 0 || self.spare < self.spare_threshold || self.media_errors > 0
        {
            Verdict::Warning
        } else if self.used_percent >= 90 {
            Verdict::Worn
        } else {
            Verdict::Good
        }
    }
}

/// NVMe log page 02h.
fn parse(log: &[u8; 512]) -> Health {
    let wide = |at: usize| u128::from_le_bytes(log[at..at + 16].try_into().unwrap());
    Health {
        critical_warning: log[0],
        temperature_c: i32::from(u16::from_le_bytes([log[1], log[2]])) - 273,
        spare: log[3],
        spare_threshold: log[4],
        used_percent: log[5],
        // One data unit is 1000 blocks of 512 bytes.
        bytes_read: wide(32).saturating_mul(512_000),
        bytes_written: wide(48).saturating_mul(512_000),
        power_cycles: wide(112),
        power_on_hours: wide(128),
        unsafe_shutdowns: wide(144),
        media_errors: wide(160),
        error_log_entries: wide(176),
    }
}

type QueryInterface = unsafe extern "C" fn(*mut c_void, CFUUIDBytes, *mut *mut c_void) -> i32;
type RefCount = unsafe extern "C" fn(*mut c_void) -> u32;

#[repr(C)]
struct PlugIn {
    reserved: *mut c_void,
    query_interface: QueryInterface,
    add_ref: RefCount,
    release: RefCount,
}

#[repr(C)]
struct NvmeSmart {
    reserved: *mut c_void,
    query_interface: QueryInterface,
    add_ref: RefCount,
    release: RefCount,
    version: u16,
    revision: u16,
    read_data: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
    identify: unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32,
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    fn IOServiceGetMatchingServices(
        port: u32,
        matching: CFMutableDictionaryRef,
        iterator: *mut u32,
    ) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOCreatePlugInInterfaceForService(
        service: u32,
        plugin_type: CFUUIDRef,
        interface_type: CFUUIDRef,
        interface: *mut *mut *mut PlugIn,
        score: *mut i32,
    ) -> i32;
    fn IODestroyPlugInInterface(interface: *mut *mut PlugIn) -> i32;
}

fn uuid(b: [u8; 16]) -> CFUUIDRef {
    // SAFETY: returns a constant CFUUID that is never released.
    unsafe {
        CFUUIDGetConstantUUIDWithBytes(
            null(),
            b[0],
            b[1],
            b[2],
            b[3],
            b[4],
            b[5],
            b[6],
            b[7],
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15],
        )
    }
}

fn smart_capable(service: u32) -> bool {
    // SAFETY: the key and the returned property are released after use.
    unsafe {
        let key = CFStringCreateWithCString(
            null(),
            c"NVMe SMART Capable".as_ptr(),
            kCFStringEncodingUTF8,
        );
        let value = IORegistryEntryCreateCFProperty(service, key, null(), 0);
        CFRelease(key.cast());
        if value.is_null() {
            return false;
        }
        CFRelease(value);
        true
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_matches(['\0', ' '])
        .to_owned()
}

fn read_service(service: u32) -> Result<Drive, String> {
    let client_type = uuid([
        0xAA, 0x0F, 0xA6, 0xF9, 0xC2, 0xD6, 0x45, 0x7F, 0xB1, 0x0B, 0x59, 0xA1, 0x32, 0x53, 0x29,
        0x2F,
    ]);
    let smart_id = uuid([
        0xCC, 0xD1, 0xDB, 0x19, 0xFD, 0x9A, 0x4D, 0xAF, 0xBF, 0x95, 0x12, 0x45, 0x4B, 0x23, 0x0A,
        0xB6,
    ]);
    let plugin_id = uuid([
        0xC2, 0x44, 0xE8, 0x58, 0x10, 0x9C, 0x11, 0xD4, 0x91, 0xD4, 0x00, 0x50, 0xE4, 0xC6, 0x42,
        0x6F,
    ]);

    // SAFETY: the structs above mirror the C vtables, every pointer is checked before use,
    // and each interface obtained is released exactly once.
    unsafe {
        let mut plugin: *mut *mut PlugIn = null_mut();
        let mut score = 0;
        let kr = IOCreatePlugInInterfaceForService(
            service,
            client_type,
            plugin_id,
            &mut plugin,
            &mut score,
        );
        if kr != 0 || plugin.is_null() {
            return Err(format!("SMART tidak bisa dibuka (kode {kr:#x})"));
        }
        let mut raw: *mut c_void = null_mut();
        let hr =
            ((**plugin).query_interface)(plugin.cast(), CFUUIDGetUUIDBytes(smart_id), &mut raw);
        if hr != 0 || raw.is_null() {
            IODestroyPlugInInterface(plugin);
            return Err(format!("antarmuka NVMe tidak tersedia (kode {hr:#x})"));
        }
        let smart = raw.cast::<*mut NvmeSmart>();

        let mut log = [0u8; 512];
        let kr = ((**smart).read_data)(raw, log.as_mut_ptr());
        let mut id = vec![0u8; 4096];
        let id_kr = ((**smart).identify)(raw, id.as_mut_ptr(), 0);
        ((**smart).release)(raw);
        IODestroyPlugInInterface(plugin);

        if kr != 0 {
            return Err(format!("gagal membaca SMART (kode {kr:#x})"));
        }
        let mut drive = Drive {
            health: parse(&log),
            ..Default::default()
        };
        if id_kr == 0 {
            drive.serial = text(&id[4..24]);
            drive.model = text(&id[24..64]);
            drive.firmware = text(&id[64..72]);
        }
        Ok(drive)
    }
}

/// Every NVMe drive that exposes SMART. USB enclosures usually do not.
pub fn drives() -> Result<Vec<Drive>, String> {
    let mut iterator = 0;
    // SAFETY: the matching dictionary is consumed by the call; objects are released.
    let kr = unsafe {
        IOServiceGetMatchingServices(
            0,
            IOServiceMatching(c"IOBlockStorageDevice".as_ptr()),
            &mut iterator,
        )
    };
    if kr != 0 {
        return Err(format!("IOKit gagal (kode {kr:#x})"));
    }
    let mut found = Vec::new();
    let mut error = None;
    loop {
        // SAFETY: iterator is valid until released below.
        let service = unsafe { IOIteratorNext(iterator) };
        if service == 0 {
            break;
        }
        if smart_capable(service) {
            match read_service(service) {
                Ok(d) => found.push(d),
                Err(e) => error = Some(e),
            }
        }
        unsafe { IOObjectRelease(service) };
    }
    unsafe { IOObjectRelease(iterator) };
    match error {
        Some(e) if found.is_empty() => Err(e),
        _ => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_page() {
        let mut log = [0u8; 512];
        log[1..3].copy_from_slice(&326u16.to_le_bytes()); // 53 °C
        (log[3], log[4], log[5]) = (100, 50, 41);
        log[48] = 2;
        let h = parse(&log);
        assert_eq!(
            (h.temperature_c, h.percent(), h.bytes_written),
            (53, 59, 1_024_000)
        );
        assert_eq!(h.verdict(), Verdict::Good);
        log[160] = 1;
        assert_eq!(parse(&log).verdict(), Verdict::Warning);
    }
}
