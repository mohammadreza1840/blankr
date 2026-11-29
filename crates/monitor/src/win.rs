//! Reading this computer: Win32, performance counters, DXGI and the registry. Nothing
//! needs administrator rights, and whatever a computer doesn't offer comes back empty.
//!
//! Handles and counter queries are opened when first wanted, kept, and closed on drop.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use std::{ptr, slice};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, GUID_DEVCLASS_BATTERY, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{FILETIME, GENERIC_READ, HANDLE, NO_ERROR};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetVolumeInformationW,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::Power::{
    BATTERY_CAPACITY_RELATIVE, BATTERY_INFORMATION, BATTERY_IS_SHORT_TERM, BATTERY_QUERY_INFORMATION, BATTERY_STATUS,
    BATTERY_SYSTEM_BATTERY, BATTERY_UNKNOWN_CAPACITY, BATTERY_WAIT_STATUS, BatteryInformation, GetSystemPowerStatus,
    IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::ProcessStatus::{ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, GetPhysicallyInstalledSystemMemory, GetSystemInfo, GetSystemWindowsDirectoryW,
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, RelationProcessorCore, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetSystemTimes};
use windows::core::{BOOL, Owned, PCWSTR, w};

use crate::{Battery, Counters, Gpu, Machine, Memory, Power, Storage, Temperature};

pub(crate) struct Source {
    /// The root of the drive Windows is on: "C:\" and a terminating zero.
    drive: [u16; 4],
    page_size: u64,
    /// The battery drivers, once there has been a reason to look for them.
    batteries: Vec<Owned<HANDLE>>,
    // The outer `None` is "not tried yet", the inner one "this computer has none".
    graphics: Option<Option<Graphics>>,
    thermal: Option<Option<Thermal>>,
}

impl Source {
    pub(crate) fn new() -> Source {
        let mut folder = [0u16; 261];
        let mut system = SYSTEM_INFO::default();
        // SAFETY: both calls only fill in what they are given.
        let length = unsafe {
            GetSystemInfo(&mut system);
            GetSystemWindowsDirectoryW(Some(&mut folder))
        };
        let letter = if length > 0 { folder[0] } else { u16::from(b'C') };
        Source {
            drive: [letter, u16::from(b':'), u16::from(b'\\'), 0],
            page_size: u64::from(system.dwPageSize),
            batteries: Vec::new(),
            graphics: None,
            thermal: None,
        }
    }

    pub(crate) fn machine(&mut self) -> Machine {
        const PROCESSOR: PCWSTR = w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0");
        let mut kilobytes = 0;
        // SAFETY: the call writes one number.
        let installed = unsafe { GetPhysicallyInstalledSystemMemory(&mut kilobytes) };
        // Some virtual machines can't say what is installed, only what Windows can use.
        let memory_total = match installed {
            Ok(()) => kilobytes * 1024,
            Err(_) => memory_status().map_or(0, |m| m.ullTotalPhys),
        };
        Machine {
            system: system_name(),
            model: model(),
            processor: registry(PROCESSOR, w!("ProcessorNameString")).unwrap_or_else(|| "Unknown processor".into()),
            cores: cores(),
            memory_total,
        }
    }

    pub(crate) fn counters(&mut self) -> Counters {
        let mut counters = Counters::default();
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: the call writes the three times.
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_ok() {
            let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
            // Kernel time includes the idle time.
            counters.cpu_total = ticks(kernel) + ticks(user);
            counters.cpu_busy = counters.cpu_total.saturating_sub(ticks(idle));
        }
        (counters.received, counters.sent) = traffic();
        counters
    }

    pub(crate) fn memory(&mut self) -> Option<Memory> {
        let status = memory_status()?;
        Some(Memory {
            used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
            total: status.ullTotalPhys,
            swap: page_file_pages().map(|pages| pages * self.page_size),
        })
    }

    pub(crate) fn storage(&mut self) -> Option<Storage> {
        let root = PCWSTR(self.drive.as_ptr());
        let (mut available, mut total) = (0, 0);
        // SAFETY: `root` is a terminated string, and the call writes the two numbers.
        unsafe { GetDiskFreeSpaceExW(root, Some(&mut available), Some(&mut total), None) }.ok()?;
        let mut label = [0u16; 261];
        // SAFETY: as above; the label is written within the buffer's length.
        let named = unsafe { GetVolumeInformationW(root, Some(&mut label), None, None, None, None) };
        let label = match named.map(|()| from_wide(&label)) {
            Ok(label) if !label.is_empty() => label,
            _ => "Local Disk".into(),
        };
        let name = format!("{label} ({}:)", String::from_utf16_lossy(&self.drive[..1]));
        (total > 0).then_some(Storage { name, total, available })
    }

    pub(crate) fn battery(&mut self) -> Option<Battery> {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: the call fills in the structure.
        unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
        // Flag 128 means there is no battery; 255, for either, that nobody knows.
        if status.BatteryFlag & 128 != 0 || status.BatteryLifePercent > 100 {
            return None;
        }
        let power = if status.BatteryFlag & 8 != 0 {
            Power::Charging
        } else if status.ACLineStatus == 1 {
            Power::PluggedIn
        } else {
            Power::OnBattery
        };
        if self.batteries.is_empty() {
            self.batteries = open_batteries();
        }
        let mut cells = Cells::default();
        let mut silent = false;
        for device in &self.batteries {
            silent |= !cells.add(**device);
        }
        // A battery that stops answering may have been removed: look again next time.
        if silent {
            self.batteries.clear();
        }
        let minutes_left = match power {
            // A trickle near full would promise days; say nothing instead.
            Power::Charging => (cells.missing * 60)
                .checked_div(cells.rate)
                .filter(|minutes| (1..24 * 60).contains(minutes))
                .map(|minutes| minutes as u32),
            Power::OnBattery => (status.BatteryLifeTime != u32::MAX).then_some(status.BatteryLifeTime / 60),
            Power::PluggedIn => None,
        };
        Some(Battery {
            charge: f64::from(status.BatteryLifePercent),
            power,
            minutes_left,
            health: (cells.designed > 0).then(|| (cells.full as f64 / cells.designed as f64 * 100.0).min(100.0)),
            cycles: (cells.cycles > 0).then_some(cells.cycles),
        })
    }

    pub(crate) fn gpu(&mut self) -> Option<Gpu> {
        self.graphics.get_or_insert_with(Graphics::open).as_mut()?.read()
    }

    pub(crate) fn temperatures(&mut self) -> (Vec<Temperature>, Option<&'static str>) {
        let thermal = self.thermal.get_or_insert_with(Thermal::open).as_mut();
        (thermal.map_or_else(Vec::new, Thermal::read), None)
    }

    pub(crate) fn uptime_seconds(&mut self) -> u64 {
        // SAFETY: takes nothing and returns a number.
        unsafe { GetTickCount64() / 1000 }
    }
}

/// The text up to the first zero.
fn from_wide(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// A string under `HKEY_LOCAL_MACHINE`, trimmed. `None` if it is missing or blank.
fn registry(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: `bytes` is the size of `buffer`, and the strings are terminated.
    let result = unsafe {
        let data = Some(buffer.as_mut_ptr().cast());
        RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, data, Some(&mut bytes))
    };
    if result != NO_ERROR {
        return None;
    }
    Some(from_wide(&buffer).trim().to_owned()).filter(|text| !text.is_empty())
}

/// "Windows 11 24H2 (build 26100)".
fn system_name() -> String {
    const KEY: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = registry(KEY, w!("CurrentBuildNumber")).and_then(|b| b.parse::<u32>().ok());
    let server = registry(KEY, w!("InstallationType")).is_some_and(|t| t.starts_with("Server"));
    // The product name still says "Windows 10" on Windows 11, so only servers use it.
    let mut name = match build {
        _ if server => registry(KEY, w!("ProductName")).unwrap_or_else(|| "Windows Server".into()),
        Some(22_000..) => "Windows 11".into(),
        Some(_) => "Windows 10".into(),
        None => "Windows".into(),
    };
    if let Some(version) = registry(KEY, w!("DisplayVersion")).or_else(|| registry(KEY, w!("ReleaseId"))) {
        name = format!("{name} {version}");
    }
    if let Some(build) = build {
        name = format!("{name} (build {build})");
    }
    name
}

/// The maker and model, as the firmware gives them.
fn model() -> String {
    // What firmware says when the maker never filled it in.
    const BLANKS: [&str; 6] = [
        "System manufacturer",
        "System Product Name",
        "System Version",
        "To Be Filled By O.E.M.",
        "Default string",
        "Not Applicable",
    ];
    let known = |name: PCWSTR| {
        registry(w!("HARDWARE\\DESCRIPTION\\System\\BIOS"), name)
            .filter(|value| !BLANKS.iter().any(|blank| value.eq_ignore_ascii_case(blank)))
    };
    let maker = known(w!("SystemManufacturer"));
    // Lenovo keeps the name people know in the version field.
    let lenovo = maker.as_ref().is_some_and(|m| m.eq_ignore_ascii_case("Lenovo"));
    let familiar = if lenovo { known(w!("SystemVersion")) } else { None };
    match (maker, familiar.or_else(|| known(w!("SystemProductName")))) {
        (Some(maker), Some(product)) if !product.to_lowercase().starts_with(&maker.to_lowercase()) => {
            format!("{maker} {product}")
        }
        (_, Some(product)) => product,
        (Some(maker), None) => maker,
        (None, None) => "PC".into(),
    }
}

/// "6 cores, 12 threads".
fn cores() -> String {
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    // SAFETY: takes a number and returns one.
    let threads = count(unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize, "thread");
    match physical_cores() {
        Some(cores) => format!("{}, {threads}", count(cores, "core")),
        None => threads,
    }
}

fn physical_cores() -> Option<usize> {
    let mut length = 0;
    // SAFETY: with no buffer this only reports the length needed (and "fails").
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut length) };
    let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
    // SAFETY: the buffer is 8-byte aligned and at least `length` bytes long.
    unsafe {
        let records = Some(buffer.as_mut_ptr().cast());
        GetLogicalProcessorInformationEx(RelationProcessorCore, records, &mut length).ok()?;
    }
    // One record per core, of varying length; each starts with its kind and its length,
    // four bytes apiece.
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut records = bytes.get(..length as usize)?;
    let mut cores = 0;
    while let Some(size) = records.get(4..8) {
        let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
        records = records.get(size.max(8)..)?;
        cores += 1;
    }
    (cores > 0).then_some(cores)
}

fn memory_status() -> Option<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure states its own size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status)
}

/// Pages in use across all page files.
fn page_file_pages() -> Option<u64> {
    unsafe extern "system" fn add(total: *mut c_void, file: *mut ENUM_PAGE_FILE_INFORMATION, _: PCWSTR) -> BOOL {
        // SAFETY: `total` is the number passed below, and `file` is valid during the call.
        unsafe { *total.cast::<u64>() += (*file).TotalInUse as u64 };
        true.into()
    }
    let mut pages = 0u64;
    // SAFETY: the callback only runs during this call, while `pages` is alive.
    let listed = unsafe { K32EnumPageFilesW(Some(add), (&raw mut pages).cast()) };
    listed.as_bool().then_some(pages)
}

/// Bytes received and sent by the real network adapters since they started. Windows also
/// lists virtual and filter interfaces, which would count the same traffic again.
fn traffic() -> (u64, u64) {
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    // SAFETY: on success `table` holds `NumEntries` rows, which are read and then freed.
    unsafe {
        if GetIfTable2(&mut table) != NO_ERROR {
            return (0, 0);
        }
        let first = (&raw const (*table).Table).cast::<MIB_IF_ROW2>();
        let rows = slice::from_raw_parts(first, (*table).NumEntries as usize);
        let totals = rows
            .iter()
            .filter(|row| {
                // Bit 0 marks a hardware interface, bit 1 a filter on top of one.
                row.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01
                    && !matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)
            })
            .fold((0u64, 0u64), |(received, sent), row| {
                (received.saturating_add(row.InOctets), sent.saturating_add(row.OutOctets))
            });
        FreeMibTable(table.cast_const().cast());
        totals
    }
}

/// Opens the driver of every battery present.
fn open_batteries() -> Vec<Owned<HANDLE>> {
    let mut devices = Vec::new();
    let class = &GUID_DEVCLASS_BATTERY;
    // SAFETY: the new list belongs to `Owned`, which destroys it.
    let list = unsafe {
        SetupDiGetClassDevsW(Some(class), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).map(|l| Owned::new(l))
    };
    let Ok(list) = list else { return devices };
    for index in 0.. {
        let mut interface =
            SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
        // SAFETY: the list is open and the structure states its size. Fails past the end.
        if unsafe { SetupDiEnumDeviceInterfaces(*list, None, class, index, &mut interface) }.is_err() {
            break;
        }
        let mut size = 0;
        // SAFETY: with no buffer this only reports the size needed (and "fails").
        let _ = unsafe { SetupDiGetDeviceInterfaceDetailW(*list, &interface, None, 0, Some(&mut size), None) };
        let header = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // The path runs on past the end of the structure; `u32`s keep it aligned.
        let mut buffer = vec![0u32; (size as usize).max(header).div_ceil(4)];
        let detail = buffer.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: the buffer is aligned and holds at least `size` bytes. `cbSize` is the
        // size of the fixed part, and the path read afterwards is terminated by Windows
        // and lives in the buffer.
        let device = unsafe {
            (*detail).cbSize = header as u32;
            SetupDiGetDeviceInterfaceDetailW(*list, &interface, Some(detail), size, None, None).and_then(|()| {
                let path = PCWSTR((&raw const (*detail).DevicePath).cast());
                let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
                let access = GENERIC_READ.0;
                CreateFileW(path, access, share, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
                    .map(|handle| Owned::new(handle))
            })
        };
        devices.extend(device.ok());
    }
    devices
}

/// Capacity, wear and charging speed, added up over the computer's own batteries.
#[derive(Default)]
struct Cells {
    designed: u64,
    full: u64,
    cycles: u32,
    /// Still to be charged, and how much goes in each hour.
    missing: u64,
    rate: u64,
}

impl Cells {
    /// Adds one battery; false if its driver didn't answer.
    fn add(&mut self, device: HANDLE) -> bool {
        // SAFETY: each question is paired with the structures Windows documents for it,
        // all of them plain numbers.
        unsafe {
            // The tag names the battery now in the slot. Zero: don't wait for one.
            let Some(tag) = ask::<u32, u32>(device, IOCTL_BATTERY_QUERY_TAG, &0).filter(|t| *t != 0) else {
                return false;
            };
            let query = BATTERY_QUERY_INFORMATION { BatteryTag: tag, InformationLevel: BatteryInformation, AtRate: 0 };
            let Some(info) = ask::<_, BATTERY_INFORMATION>(device, IOCTL_BATTERY_QUERY_INFORMATION, &query) else {
                return false;
            };
            // Leave out uninterruptible power supplies and the batteries of accessories.
            if info.Capabilities & BATTERY_SYSTEM_BATTERY == 0 || info.Capabilities & BATTERY_IS_SHORT_TERM != 0 {
                return true;
            }
            self.cycles = self.cycles.max(info.CycleCount);
            let full = info.FullChargedCapacity;
            if full == 0 || full == BATTERY_UNKNOWN_CAPACITY {
                return true;
            }
            if info.DesignedCapacity != 0 && info.DesignedCapacity != BATTERY_UNKNOWN_CAPACITY {
                self.designed += u64::from(info.DesignedCapacity);
                self.full += u64::from(full);
            }
            let wait = BATTERY_WAIT_STATUS { BatteryTag: tag, ..Default::default() };
            if let Some(now) = ask::<_, BATTERY_STATUS>(device, IOCTL_BATTERY_QUERY_STATUS, &wait) {
                // Some report capacity only as a share, which says nothing about time.
                let known =
                    info.Capabilities & BATTERY_CAPACITY_RELATIVE == 0 && now.Capacity != BATTERY_UNKNOWN_CAPACITY;
                // The rate is positive while charging; "unknown" is the lowest number.
                if known && now.Rate > 0 {
                    self.missing += u64::from(full.saturating_sub(now.Capacity));
                    self.rate += u64::from(now.Rate.unsigned_abs());
                }
            }
            true
        }
    }
}

/// One question to a driver: a fixed-size value in, another out.
///
/// # Safety
/// `I` and `O` must be what `code` expects, and any bytes must make a valid `O`.
unsafe fn ask<I, O: Default>(device: HANDLE, code: u32, input: &I) -> Option<O> {
    let mut output = O::default();
    let mut written = 0;
    // SAFETY: each pointer comes with the size of what it points to, and the handle was
    // opened for synchronous use, so nothing is kept after the call.
    unsafe {
        DeviceIoControl(
            device,
            code,
            Some(ptr::from_ref(input).cast()),
            size_of::<I>() as u32,
            Some(ptr::from_mut(&mut output).cast()),
            size_of::<O>() as u32,
            Some(&mut written),
            None,
        )
    }
    .ok()?;
    (written as usize == size_of::<O>()).then_some(output)
}

/// A set of performance counters, read together.
struct Query {
    handle: Owned<PDH_HQUERY>,
    /// Reused for every list of instances; `u64`s keep it aligned.
    buffer: Vec<u64>,
}

impl Query {
    fn open() -> Option<Query> {
        let mut handle = PDH_HQUERY::default();
        // SAFETY: on success `handle` is a new query, which `Owned` closes.
        let handle = unsafe {
            if PdhOpenQueryW(None, 0, &mut handle) != 0 {
                return None;
            }
            Owned::new(handle)
        };
        Some(Query { handle, buffer: Vec::new() })
    }

    /// Adds a counter by its English name, whatever language Windows is in.
    fn add(&self, path: PCWSTR) -> Option<PDH_HCOUNTER> {
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: the query is open and `path` is a terminated string.
        let status = unsafe { PdhAddEnglishCounterW(*self.handle, path, 0, &mut counter) };
        (status == 0).then_some(counter)
    }

    fn collect(&self) -> bool {
        // SAFETY: the query is open.
        unsafe { PdhCollectQueryData(*self.handle) == 0 }
    }

    /// Calls `each` with the name and value of every instance of a wildcard counter, as
    /// last collected. False if the list couldn't be read.
    fn read(&mut self, counter: PDH_HCOUNTER, mut each: impl FnMut(&str, f64)) -> bool {
        // Usually one call. Instances come and go, so the buffer may have to grow.
        for _ in 0..5 {
            let mut bytes = (self.buffer.len() * 8) as u32;
            let mut count = 0;
            let items = (bytes > 0).then(|| self.buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>());
            // SAFETY: `items` is absent, or an aligned buffer of `bytes` bytes.
            let status =
                unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, items) };
            match status {
                0 => {
                    let Some(items) = items else { return true };
                    // SAFETY: Windows wrote `count` items at the start of the buffer.
                    for item in unsafe { slice::from_raw_parts(items, count as usize) } {
                        let value = &item.FmtValue;
                        if matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
                            // SAFETY: the name is a terminated string further along the
                            // buffer, and a double is what was asked for.
                            let (name, number) = unsafe { (item.szName.as_wide(), value.Anonymous.doubleValue) };
                            each(&String::from_utf16_lossy(name), number);
                        }
                    }
                    return true;
                }
                // The size needed is only dependable when asked for without a buffer.
                PDH_MORE_DATA if self.buffer.is_empty() => {
                    // With room to spare for instances that appear later.
                    self.buffer.resize((bytes as usize + bytes as usize / 4).div_ceil(8), 0);
                }
                PDH_MORE_DATA => self.buffer.clear(),
                _ => return false,
            }
        }
        false
    }
}

/// Dedicated memory below this is a small reservation by graphics built into the
/// processor, which really use the computer's memory.
const OWN_MEMORY: u64 = 512 << 20;
/// Counters last collected longer ago than this (the tab was away) would only give an
/// average over the gap.
const STALE: Duration = Duration::from_secs(10);

struct Adapter {
    name: String,
    /// How counter instances refer to it.
    id: String,
    dedicated: u64,
}

/// The adapter shown: the real one with the most memory of its own, or failing that the
/// software renderer.
fn pick_adapter(factory: &IDXGIFactory1) -> Option<Adapter> {
    let mut best = None;
    for index in 0.. {
        // SAFETY: plain COM calls; the list ends with an error.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        // SAFETY: as above.
        let Ok(found) = (unsafe { adapter.GetDesc1() }) else { continue };
        // The second test is for the "Microsoft Basic Render Driver".
        let real = found.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
            && (found.VendorId, found.DeviceId) != (0x1414, 0x8c);
        let rank = (real, found.DedicatedVideoMemory);
        // The first of equals, which is the one driving the main screen.
        if best.as_ref().is_none_or(|(top, _)| rank > *top) {
            best = Some((rank, found));
        }
    }
    best.map(|(_, found)| Adapter {
        name: from_wide(&found.Description).trim().to_owned(),
        id: format!("luid_0x{:08X}_0x{:08X}_", found.AdapterLuid.HighPart, found.AdapterLuid.LowPart),
        dedicated: found.DedicatedVideoMemory as u64,
    })
}

/// Whether a counter instance ("pid_4_luid_0x00000000_0x0000C85A_phys_0...") is about
/// the adapter with this id.
fn belongs(instance: &str, id: &str) -> bool {
    let from = instance.find("luid_");
    from.and_then(|at| instance.get(at..at + id.len())).is_some_and(|found| found.eq_ignore_ascii_case(id))
}

struct GpuCounters {
    query: Query,
    engines: Option<PDH_HCOUNTER>,
    dedicated: Option<PDH_HCOUNTER>,
    shared: Option<PDH_HCOUNTER>,
    collected: Option<Instant>,
}

impl GpuCounters {
    fn open() -> Option<GpuCounters> {
        let query = Query::open()?;
        let engines = query.add(w!("\\GPU Engine(*)\\Utilization Percentage"));
        let dedicated = query.add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage"));
        let shared = query.add(w!("\\GPU Adapter Memory(*)\\Shared Usage"));
        let any = engines.or(dedicated).or(shared).is_some();
        any.then_some(GpuCounters { query, engines, dedicated, shared, collected: None })
    }

    /// How busy the adapter is and how much memory it is using.
    fn read(&mut self, adapter: &Adapter) -> (Option<f64>, Option<u64>) {
        if !self.query.collect() {
            self.collected = None;
            return (None, None);
        }
        // Utilization is measured between two collections.
        let measured = self.collected.replace(Instant::now()).is_some_and(|then| then.elapsed() < STALE);
        let usage = self.engines.filter(|_| measured).and_then(|counter| {
            // There is an instance for each process on each engine. As in Task Manager,
            // add up the processes on each engine and show the busiest engine.
            let mut engines = HashMap::<String, f64>::new();
            let read = self.query.read(counter, |instance, percent| {
                // What follows the process and adapter names the engine itself.
                let Some(engine) = instance.find("phys_").map(|at| &instance[at..]) else { return };
                if percent > 0.0 && belongs(instance, &adapter.id) {
                    match engines.get_mut(engine) {
                        Some(sum) => *sum += percent,
                        None => drop(engines.insert(engine.to_owned(), percent)),
                    }
                }
            });
            read.then(|| engines.into_values().fold(0.0, f64::max).min(100.0))
        });
        let dedicated = self.memory(self.dedicated, adapter);
        let used = if adapter.dedicated >= OWN_MEMORY {
            dedicated
        } else {
            self.memory(self.shared, adapter).map(|shared| shared + dedicated.unwrap_or(0))
        };
        (usage, used)
    }

    fn memory(&mut self, counter: Option<PDH_HCOUNTER>, adapter: &Adapter) -> Option<u64> {
        let mut total = None;
        self.query.read(counter?, |instance, bytes| {
            if belongs(instance, &adapter.id) {
                *total.get_or_insert(0) += bytes as u64;
            }
        });
        total
    }
}

struct Graphics {
    factory: IDXGIFactory1,
    adapter: Option<Adapter>,
    counters: Option<GpuCounters>,
}

impl Graphics {
    fn open() -> Option<Graphics> {
        // SAFETY: creates a COM object, released when dropped.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
        let adapter = pick_adapter(&factory);
        Some(Graphics { factory, adapter, counters: GpuCounters::open() })
    }

    fn read(&mut self) -> Option<Gpu> {
        // A driver update or a docked adapter makes the list, and the ids, out of date.
        // SAFETY: a plain COM call.
        if !unsafe { self.factory.IsCurrent() }.as_bool() {
            // SAFETY: as in `open`.
            self.factory = unsafe { CreateDXGIFactory1() }.ok()?;
            self.adapter = pick_adapter(&self.factory);
        }
        let adapter = self.adapter.as_ref()?;
        let (usage, memory_used) = self.counters.as_mut().map_or((None, None), |c| c.read(adapter));
        Some(Gpu {
            name: adapter.name.clone(),
            usage,
            memory_used,
            memory_total: (adapter.dedicated >= OWN_MEMORY).then_some(adapter.dedicated),
        })
    }
}

/// The temperature zones the firmware describes, which many computers don't.
struct Thermal {
    query: Query,
    counter: PDH_HCOUNTER,
    /// Counter units in one kelvin.
    per_kelvin: f64,
}

impl Thermal {
    fn open() -> Option<Thermal> {
        let query = Query::open()?;
        let (counter, per_kelvin) = query
            .add(w!("\\Thermal Zone Information(*)\\High Precision Temperature"))
            .map(|counter| (counter, 10.0))
            .or_else(|| query.add(w!("\\Thermal Zone Information(*)\\Temperature")).map(|counter| (counter, 1.0)))?;
        Some(Thermal { query, counter, per_kelvin })
    }

    fn read(&mut self) -> Vec<Temperature> {
        let mut zones = Vec::new();
        if self.query.collect() {
            let per_kelvin = self.per_kelvin;
            self.query.read(self.counter, |instance, value| {
                let celsius = value / per_kelvin - 273.15;
                // Unused zones report nothing sensible, such as zero kelvin.
                if (1.0..=125.0).contains(&celsius) {
                    // "\_TZ.TZ00" is zone TZ00.
                    let zone = instance.rsplit(['.', '\\']).next().unwrap_or(instance);
                    zones.push(Temperature { name: format!("Thermal zone {zone}"), celsius });
                }
            });
        }
        zones.sort_by(|a, b| a.name.cmp(&b.name));
        zones
    }
}
