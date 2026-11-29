//! Reading a Mac: sysctl and Mach for the processor, memory and network, IOKit for the
//! battery, graphics and temperature sensors, Foundation for the disk and thermal state.
//!
//! macOS has no public way to read temperatures. The sensors of Apple silicon are read
//! through functions looked up while running, so if they go away the page only loses
//! those rows.

use std::cell::OnceCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::{size_of, zeroed};
use std::ptr::{NonNull, null, null_mut};
use std::time::{SystemTime, UNIX_EPOCH};

use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFArray, CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{
    NSArray, NSNumber, NSProcessInfo, NSProcessInfoThermalState, NSString, NSURL,
    NSURLVolumeAvailableCapacityForImportantUsageKey, NSURLVolumeAvailableCapacityKey, NSURLVolumeLocalizedNameKey,
    NSURLVolumeTotalCapacityKey,
};

use crate::{Battery, Counters, Gpu, Machine, Memory, Power, Storage, Temperature};

pub(crate) struct Source {
    host: libc::mach_port_t,
    memory_total: u64,
    page_size: u64,
    /// Processor ticks at the last look. They are 32 bits wide and wrap around.
    ticks: [u32; 4],
    /// Each network adapter's index, bytes in and bytes out at the last look.
    links: Vec<(c_int, u64, u64)>,
    totals: Counters,
    battery: Option<IoObject>,
    graphics: Option<Graphics>,
    sensors: OnceCell<Option<Sensors>>,
}

impl Source {
    pub(crate) fn new() -> Source {
        Source {
            // SAFETY: takes nothing; asked once and kept, as each call adds a port right.
            #[allow(deprecated)]
            host: unsafe { libc::mach_host_self() },
            // SAFETY: any bytes are a valid integer.
            memory_total: unsafe { sysctl(c"hw.memsize") }.unwrap_or(0),
            // SAFETY: asks for a constant of the system.
            page_size: u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(0),
            ticks: [0; 4],
            links: Vec::new(),
            totals: Counters::default(),
            battery: IoObject::matching(c"AppleSmartBattery").into_iter().next(),
            graphics: None,
            sensors: OnceCell::new(),
        }
    }

    pub(crate) fn machine(&mut self) -> Machine {
        let version = sysctl_string(c"kern.osproductversion").unwrap_or_default();
        Machine {
            system: format!("macOS {version}").trim_end().to_owned(),
            model: sysctl_string(c"hw.model").unwrap_or_default(),
            processor: sysctl_string(c"machdep.cpu.brand_string").unwrap_or_default(),
            cores: cores(),
            memory_total: self.memory_total,
        }
    }

    pub(crate) fn counters(&mut self) -> Counters {
        self.count_processor();
        self.count_network();
        self.totals
    }

    fn count_processor(&mut self) {
        // SAFETY: plain integers, for which zero is a valid value.
        let mut load: libc::host_cpu_load_info = unsafe { zeroed() };
        let mut count = (size_of::<libc::host_cpu_load_info>() / size_of::<libc::integer_t>()) as u32;
        // SAFETY: the buffer is the structure this request fills, and `count` is its length.
        let status =
            unsafe { libc::host_statistics(self.host, libc::HOST_CPU_LOAD_INFO, (&raw mut load).cast(), &mut count) };
        if status != 0 {
            return;
        }
        let spent: [u64; 4] = std::array::from_fn(|i| u64::from(load.cpu_ticks[i].wrapping_sub(self.ticks[i])));
        self.ticks = load.cpu_ticks;
        let total: u64 = spent.iter().sum();
        self.totals.cpu_total += total;
        self.totals.cpu_busy += total - spent[libc::CPU_STATE_IDLE as usize];
    }

    /// Adds what each real adapter moved since the last look. Loopback, VPN tunnels and
    /// bridges carry the same bytes again, so only the "en" hardware ports count.
    fn count_network(&mut self) {
        let Some(count) = interface_count() else { return };
        let mut now = Vec::with_capacity(self.links.len());
        for (index, adapter) in (1..=count).filter_map(|i| Some((i, interface(i)?))) {
            if !is_hardware(&adapter) {
                continue;
            }
            let (received, sent) = (adapter.ifmd_data.ifi_ibytes, adapter.ifmd_data.ifi_obytes);
            // A new adapter's past traffic isn't traffic of this moment.
            if let Some(&(_, was_received, was_sent)) = self.links.iter().find(|l| l.0 == index) {
                self.totals.received += received.saturating_sub(was_received);
                self.totals.sent += sent.saturating_sub(was_sent);
            }
            now.push((index, received, sent));
        }
        self.links = now;
    }

    /// "Memory Used" as Activity Monitor counts it: app memory, wired and compressed.
    pub(crate) fn memory(&mut self) -> Option<Memory> {
        // SAFETY: plain integers, for which zero is a valid value.
        let mut pages: libc::vm_statistics64 = unsafe { zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: the buffer is the structure this request fills, and `count` is its length.
        let status =
            unsafe { libc::host_statistics64(self.host, libc::HOST_VM_INFO64, (&raw mut pages).cast(), &mut count) };
        let total = self.memory_total;
        if status != 0 || total == 0 {
            return None;
        }
        let app = u64::from(pages.internal_page_count).saturating_sub(u64::from(pages.purgeable_count));
        let used = app + u64::from(pages.wire_count) + u64::from(pages.compressor_page_count);
        // SAFETY: `vm.swapusage` is this structure of integers.
        let swap = unsafe { sysctl::<libc::xsw_usage>(c"vm.swapusage") }.map(|s| s.xsu_used);
        Some(Memory { used: (used * self.page_size).min(total), total, swap })
    }

    /// The startup disk. "Available" includes what macOS would clear to make room, as in
    /// Finder.
    pub(crate) fn storage(&mut self) -> Option<Storage> {
        autoreleasepool(|_| {
            // A new URL each time: a URL remembers the values it has already given.
            let root = NSURL::fileURLWithPath(&NSString::from_str("/"));
            // SAFETY: constant strings exported by Foundation.
            let [name, total, important, plain] = unsafe {
                [
                    NSURLVolumeLocalizedNameKey,
                    NSURLVolumeTotalCapacityKey,
                    NSURLVolumeAvailableCapacityForImportantUsageKey,
                    NSURLVolumeAvailableCapacityKey,
                ]
            };
            let keys = NSArray::from_slice(&[name, total, important, plain]);
            let values = root.resourceValuesForKeys_error(&keys).ok()?;
            let number = |key| {
                let value = values.objectForKey(key)?;
                value.downcast_ref::<NSNumber>().map(NSNumber::unsignedLongLongValue)
            };
            let total = number(total).filter(|t| *t > 0)?;
            // Zero means the volume has no such figure.
            let available = number(important).filter(|a| *a > 0).or_else(|| number(plain))?;
            let name = values.objectForKey(name).and_then(|n| n.downcast_ref::<NSString>().map(NSString::to_string));
            Some(Storage { name: name.unwrap_or_default(), total, available: available.min(total) })
        })
    }

    pub(crate) fn battery(&mut self) -> Option<Battery> {
        let source = internal_battery()?;
        if flag(&source, "Is Present") == Some(false) {
            return None;
        }
        let full = integer(&source, "Max Capacity").filter(|m| *m > 0)?;
        let charge = integer(&source, "Current Capacity")? as f64 / full as f64 * 100.0;
        let power = if flag(&source, "Is Charging") == Some(true) {
            Power::Charging
        } else if value(&source, "Power Source State").and_then(text).as_deref() == Some("AC Power") {
            Power::PluggedIn
        } else {
            Power::OnBattery
        };
        let time = match power {
            Power::Charging => integer(&source, "Time to Full Charge"),
            Power::OnBattery => integer(&source, "Time to Empty"),
            Power::PluggedIn => None,
        };
        // -1 while macOS is still working it out.
        let minutes_left = time.and_then(|m| u32::try_from(m).ok()).filter(|m| *m > 0);
        let (health, cycles) = self.battery.as_ref().map_or((None, None), wear);
        Some(Battery { charge: charge.clamp(0.0, 100.0), power, minutes_left, health, cycles })
    }

    pub(crate) fn gpu(&mut self) -> Option<Gpu> {
        let read = |g: &Graphics| g.entry.property("PerformanceStatistics").and_then(dictionary);
        let mut statistics = self.graphics.as_ref().and_then(read);
        if statistics.is_none() {
            // The first time, or an external card has gone.
            self.graphics = Graphics::find();
            statistics = self.graphics.as_ref().and_then(read);
        }
        let graphics = self.graphics.as_ref()?;
        let statistics = statistics?;
        let bytes = |key| integer(&statistics, key).and_then(|b| u64::try_from(b).ok());
        let usage = integer(&statistics, "Device Utilization %").or_else(|| integer(&statistics, "GPU Activity(%)"));
        let own = graphics.memory_total;
        Some(Gpu {
            name: graphics.name.clone(),
            usage: usage.map(|u| (u as f64).clamp(0.0, 100.0)),
            memory_used: bytes(if own.is_some() { "vramUsedBytes" } else { "In use system memory" }),
            memory_total: own,
        })
    }

    pub(crate) fn temperatures(&mut self) -> (Vec<Temperature>, Option<&'static str>) {
        let mut readings = self.sensors.get_or_init(Sensors::find).as_ref().map_or_else(Vec::new, Sensors::read);
        if !readings.iter().any(|r| r.name == BATTERY) {
            // Hundredths of a degree. Not every version of macOS lists it.
            let raw = self.battery.as_ref().and_then(|b| b.battery_number("Temperature"));
            if let Some(celsius) = raw.map(|t| t as f64 / 100.0).filter(|c| plausible(*c)) {
                readings.push(Temperature { name: BATTERY.to_owned(), celsius });
            }
        }
        let state = autoreleasepool(|_| match NSProcessInfo::processInfo().thermalState() {
            NSProcessInfoThermalState::Nominal => Some("Normal"),
            NSProcessInfoThermalState::Fair => Some("Fair"),
            NSProcessInfoThermalState::Serious => Some("Serious"),
            NSProcessInfoThermalState::Critical => Some("Critical"),
            _ => None,
        });
        (readings, state)
    }

    pub(crate) fn uptime_seconds(&mut self) -> u64 {
        // Counted from the start-up time, so that time asleep is included.
        // SAFETY: `kern.boottime` is a timeval.
        let started = unsafe { sysctl::<libc::timeval>(c"kern.boottime") };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
        match (started, now) {
            (Some(started), Some(now)) => now.as_secs().saturating_sub(started.tv_sec.max(0) as u64),
            _ => 0,
        }
    }
}

// sysctl

/// A fixed-size value.
///
/// # Safety
///
/// Every pattern of bytes must be a valid `T`.
unsafe fn sysctl<T: Copy>(name: &CStr) -> Option<T> {
    // SAFETY: the caller promises that zero, like any bytes, is a valid `T`.
    let mut value: T = unsafe { zeroed() };
    let mut size = size_of::<T>();
    // SAFETY: a C string and a buffer of the stated size; nothing is being set.
    let status = unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut size, null_mut(), 0) };
    (status == 0 && size == size_of::<T>()).then_some(value)
}

/// A 32-bit number.
fn sysctl_u32(name: &CStr) -> Option<u32> {
    // SAFETY: any bytes are a valid integer.
    unsafe { sysctl(name) }
}

fn sysctl_string(name: &CStr) -> Option<String> {
    let mut buffer = [0u8; 128];
    let mut size = buffer.len();
    // SAFETY: a C string and a buffer of the stated size; nothing is being set.
    let status = unsafe { libc::sysctlbyname(name.as_ptr(), buffer.as_mut_ptr().cast(), &mut size, null_mut(), 0) };
    let text = CStr::from_bytes_until_nul(buffer.get(..size)?).ok()?;
    (status == 0).then(|| text.to_string_lossy().trim().to_owned())
}

/// "10 cores (4 performance, 6 efficiency)" or "6 cores, 12 threads".
fn cores() -> String {
    let Some(cores) = sysctl_u32(c"hw.physicalcpu") else { return String::new() };
    // Apple silicon has more than one kind of core, each with a name.
    let kinds: Vec<String> = (0..sysctl_u32(c"hw.nperflevels").unwrap_or(0))
        .filter_map(|level| {
            let key = |what| std::ffi::CString::new(format!("hw.perflevel{level}.{what}")).ok();
            let count = sysctl_u32(&key("physicalcpu")?)?;
            Some(format!("{count} {}", sysctl_string(&key("name")?)?.to_lowercase()))
        })
        .collect();
    match sysctl_u32(c"hw.logicalcpu") {
        _ if kinds.len() > 1 => format!("{cores} cores ({})", kinds.join(", ")),
        Some(threads) if threads > cores => format!("{cores} cores, {threads} threads"),
        _ => format!("{cores} cores"),
    }
}

// Network
//
// These come from the interface statistics MIB. The better known routing table and
// `getifaddrs` give ordinary programs byte counts cut to 32 bits.

/// IFT_ETHER, which Wi-Fi also reports.
const ETHERNET: u8 = 6;

/// A value from the "generic link layer" branch of sysctl.
///
/// # Safety
///
/// Every pattern of bytes must be a valid `T`.
unsafe fn link_sysctl<T: Copy>(leaf: &[c_int]) -> Option<T> {
    let mut name = [&[libc::CTL_NET, libc::PF_LINK, libc::NETLINK_GENERIC], leaf].concat();
    // SAFETY: the caller promises that zero, like any bytes, is a valid `T`.
    let mut value: T = unsafe { zeroed() };
    let mut size = size_of::<T>();
    // SAFETY: a name of the stated length and a buffer of the stated size.
    let status = unsafe {
        libc::sysctl(name.as_mut_ptr(), name.len() as u32, (&raw mut value).cast(), &mut size, null_mut(), 0)
    };
    (status == 0 && size == size_of::<T>()).then_some(value)
}

/// The highest interface number in use.
fn interface_count() -> Option<c_int> {
    // SAFETY: the count is an integer.
    unsafe { link_sysctl(&[libc::IFMIB_SYSTEM, libc::IFMIB_IFCOUNT]) }
}

fn interface(index: c_int) -> Option<libc::ifmibdata> {
    // SAFETY: the reply is this structure of integers and characters.
    unsafe { link_sysctl(&[libc::IFMIB_IFDATA, index, libc::IFDATA_GENERAL]) }
}

/// Whether this is a real port: "en0", "en1" and so on.
fn is_hardware(adapter: &libc::ifmibdata) -> bool {
    let name = adapter.ifmd_name.map(|c| c as u8);
    let name = name.split(|&b| b == 0).next().unwrap_or_default();
    adapter.ifmd_data.ifi_type == ETHERNET
        && name.strip_prefix(b"en").is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
}

// IOKit and Core Foundation

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *mut CFType;
    fn IOPSCopyPowerSourcesList(info: &CFType) -> *mut CFArray;
    fn IOPSGetPowerSourceDescription(info: &CFType, source: &CFType) -> *const CFDictionary;
    fn IOServiceMatching(class: *const c_char) -> *mut CFDictionary;
    fn IOServiceGetMatchingServices(port: u32, matching: *mut CFDictionary, iterator: *mut u32) -> c_int;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> c_int;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut CFType;
    fn IORegistryEntrySearchCFProperty(
        entry: u32,
        plane: *const c_char,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut CFType;
}

/// Look in the entry itself and then in the ones it hangs from.
const SEARCH_PARENTS: u32 = 1 | 2;

/// Takes over an object that a "Create" or "Copy" function returned.
///
/// # Safety
///
/// `object` must be null or a Core Foundation object of type `T` that the caller owns.
unsafe fn owned<T: objc2_core_foundation::Type>(object: *mut T) -> Option<CFRetained<T>> {
    // SAFETY: not null, and owned by us as the caller promises.
    NonNull::new(object).map(|o| unsafe { CFRetained::from_raw(o) })
}

/// A dictionary as the system hands them out: named by strings.
type Dictionary = CFDictionary<CFString, CFType>;

fn dictionary(object: CFRetained<CFType>) -> Option<CFRetained<Dictionary>> {
    let object = object.downcast::<CFDictionary>().ok()?;
    // SAFETY: property and power source dictionaries have string keys and CF values.
    Some(unsafe { CFRetained::cast_unchecked(object) })
}

fn value(from: &Dictionary, key: &'static str) -> Option<CFRetained<CFType>> {
    from.get(&CFString::from_static_str(key))
}

fn number(object: CFRetained<CFType>) -> Option<i64> {
    object.downcast_ref::<CFNumber>()?.as_i64()
}

fn integer(from: &Dictionary, key: &'static str) -> Option<i64> {
    value(from, key).and_then(number)
}

fn flag(from: &Dictionary, key: &'static str) -> Option<bool> {
    value(from, key)?.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool)
}

/// A string, or the bytes of one, which is how some drivers store names.
fn text(object: CFRetained<CFType>) -> Option<String> {
    if let Some(string) = object.downcast_ref::<CFString>() {
        return Some(string.to_string());
    }
    let bytes = object.downcast_ref::<CFData>()?.to_vec();
    Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_owned())
}

/// An entry in the I/O Registry, released when dropped.
struct IoObject(u32);

impl IoObject {
    /// The running services of one class.
    fn matching(class: &CStr) -> Vec<IoObject> {
        let mut iterator = 0;
        // SAFETY: a C string. The dictionary made from it is consumed by the search.
        let status = unsafe { IOServiceGetMatchingServices(0, IOServiceMatching(class.as_ptr()), &mut iterator) };
        if status != 0 {
            return Vec::new();
        }
        let iterator = IoObject(iterator);
        // SAFETY: a live iterator; each object it returns is ours to release.
        std::iter::from_fn(|| Some(unsafe { IOIteratorNext(iterator.0) }).filter(|o| *o != 0).map(IoObject)).collect()
    }

    fn property(&self, key: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(key);
        // SAFETY: a live entry and a string; the result is ours.
        unsafe { owned(IORegistryEntryCreateCFProperty(self.0, &key, null(), 0)) }
    }

    fn inherited_property(&self, key: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(key);
        let plane = c"IOService".as_ptr();
        // SAFETY: a live entry, a plane name and a string; the result is ours.
        unsafe { owned(IORegistryEntrySearchCFProperty(self.0, plane, &key, null(), SEARCH_PARENTS)) }
    }

    /// A battery figure. Newer versions of macOS keep some inside "BatteryData".
    fn battery_number(&self, key: &'static str) -> Option<i64> {
        self.property(key)
            .and_then(number)
            .or_else(|| integer(&*self.property("BatteryData").and_then(dictionary)?, key))
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        // SAFETY: an object we own, released once.
        unsafe { IOObjectRelease(self.0) };
    }
}

// Battery

/// What the power manager says about the built-in battery, if there is one.
fn internal_battery() -> Option<CFRetained<Dictionary>> {
    // SAFETY: takes nothing and returns an object we own.
    let info = unsafe { owned(IOPSCopyPowerSourcesInfo()) }?;
    // SAFETY: the object from above; the list is ours.
    let list = unsafe { owned(IOPSCopyPowerSourcesList(&info)) }?;
    // SAFETY: the list holds Core Foundation objects.
    let list: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(list) };
    list.iter().find_map(|source| {
        // SAFETY: both come from above. The result belongs to `info`, so it is retained
        // here to outlive it.
        let description = unsafe {
            let description = IOPSGetPowerSourceDescription(&info, &source);
            CFRetained::retain(NonNull::new(description.cast_mut())?)
        };
        // SAFETY: a description is keyed by strings.
        let description: CFRetained<Dictionary> = unsafe { CFRetained::cast_unchecked(description) };
        let kind = value(&description, "Type").and_then(text);
        (kind.as_deref() == Some("InternalBattery")).then_some(description)
    })
}

/// Health (what it holds against what it was designed to hold) and charge cycles.
fn wear(battery: &IoObject) -> (Option<f64>, Option<u32>) {
    let design = battery.battery_number("DesignCapacity").filter(|d| *d > 0);
    // In mAh. "MaxCapacity" is only that on Intel; elsewhere it is a percentage.
    let full = battery
        .battery_number("NominalChargeCapacity")
        .or_else(|| battery.battery_number("AppleRawMaxCapacity"))
        .or_else(|| battery.battery_number("MaxCapacity").filter(|m| *m > 100))
        .filter(|f| *f > 0);
    let health = full.zip(design).map(|(full, design)| (full as f64 / design as f64 * 100.0).min(100.0));
    let cycles = battery.battery_number("CycleCount").and_then(|c| u32::try_from(c).ok());
    (health, cycles)
}

// Graphics

struct Graphics {
    entry: IoObject,
    name: String,
    /// Only for a card with memory of its own.
    memory_total: Option<u64>,
}

impl Graphics {
    /// The graphics processor to show: one with its own memory if there is one.
    fn find() -> Option<Graphics> {
        let mut found: Vec<Graphics> = IoObject::matching(c"IOAccelerator")
            .into_iter()
            .filter(|entry| entry.property("PerformanceStatistics").is_some())
            .map(|entry| {
                let name = entry.inherited_property("model").and_then(text).unwrap_or_default();
                // Intel's built-in graphics also state a size, but borrow it.
                let megabytes = entry.inherited_property("VRAM,totalMB").and_then(number);
                let memory_total = megabytes.filter(|m| *m > 0 && !name.starts_with("Intel")).map(|m| (m as u64) << 20);
                Graphics { entry, name, memory_total }
            })
            .collect();
        found.sort_by_key(|g| g.memory_total.is_none());
        found.into_iter().next()
    }
}

// Temperatures

const BATTERY: &str = "Battery";

/// The rows shown, how sensors' own names tell them apart, and how many of each to
/// read. Each sensor takes up to a millisecond or two, and neighbours agree closely.
const GROUPS: [(&str, &[&str], usize); 4] = [
    ("Processor", &["tdie", "ACC MTR"], 4),
    ("Graphics", &["GPU MTR"], 2),
    ("Storage", &["NAND"], 1),
    (BATTERY, &["gas gauge battery"], 1),
];

/// HID usage page and usage of Apple's temperature sensors.
const SENSOR_USAGE: (i32, i32) = (0xff00, 5);
const TEMPERATURE_EVENT: i64 = 15;

fn plausible(celsius: f64) -> bool {
    celsius > 1.0 && celsius < 125.0
}

type CreateClient = unsafe extern "C" fn(*const c_void) -> *mut CFType;
type SetMatching = unsafe extern "C" fn(&CFType, &CFDictionary) -> c_int;
type CopyServices = unsafe extern "C" fn(&CFType) -> *mut CFArray;
type CopyProperty = unsafe extern "C" fn(&CFType, &CFString) -> *mut CFType;
type CopyEvent = unsafe extern "C" fn(&CFType, i64, i32, i64) -> *mut CFType;
type FloatValue = unsafe extern "C" fn(&CFType, i32) -> f64;

/// A function of the system that may not be there.
///
/// # Safety
///
/// `F` must be the function pointer type of the function called `name`.
unsafe fn function<F: Copy>(name: &CStr) -> Option<F> {
    // SAFETY: looks a C string up among the libraries already loaded.
    let address = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    // SAFETY: a non-null address of the function the caller described.
    (!address.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, F>(&address) })
}

struct Sensors {
    copy_event: CopyEvent,
    float_value: FloatValue,
    /// Which group each chosen sensor belongs to.
    chosen: Vec<(usize, CFRetained<CFType>)>,
    /// The sensors work only while the client that listed them is alive.
    _client: CFRetained<CFType>,
}

impl Sensors {
    fn find() -> Option<Sensors> {
        // SAFETY: each type is the signature of the function named, as in IOKit's headers.
        let (create, set_matching, copy_services, copy_property, copy_event, float_value) = unsafe {
            (
                function::<CreateClient>(c"IOHIDEventSystemClientCreate")?,
                function::<SetMatching>(c"IOHIDEventSystemClientSetMatching")?,
                function::<CopyServices>(c"IOHIDEventSystemClientCopyServices")?,
                function::<CopyProperty>(c"IOHIDServiceClientCopyProperty")?,
                function::<CopyEvent>(c"IOHIDServiceClientCopyEvent")?,
                function::<FloatValue>(c"IOHIDEventGetFloatValue")?,
            )
        };
        // SAFETY: the default allocator; the client is ours.
        let client = unsafe { owned(create(null())) }?;
        let keys = ["PrimaryUsagePage", "PrimaryUsage"].map(CFString::from_static_str);
        let values = [SENSOR_USAGE.0, SENSOR_USAGE.1].map(CFNumber::new_i32);
        let matching = CFDictionary::from_slices(&[&*keys[0], &*keys[1]], &[&*values[0], &*values[1]]);
        // SAFETY: a live client and a dictionary of strings to numbers.
        unsafe { set_matching(&client, matching.as_ref()) };
        // SAFETY: a live client; the list is ours.
        let services = unsafe { owned(copy_services(&client)) }?;
        // SAFETY: the list holds service objects, which are Core Foundation objects.
        let services: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(services) };
        let product = CFString::from_static_str("Product");
        let mut named: Vec<(String, CFRetained<CFType>)> = services
            .iter()
            .filter_map(|service| {
                // SAFETY: a live service and a string; the result is ours.
                let name = unsafe { owned(copy_property(&service, &product)) }.and_then(text)?;
                Some((name, service))
            })
            .collect();
        named.sort_by(|a, b| a.0.cmp(&b.0));
        let mut chosen = Vec::new();
        for (group, (_, marks, most)) in GROUPS.iter().enumerate() {
            let members: Vec<_> = named.iter().filter(|(name, _)| marks.iter().any(|m| name.contains(m))).collect();
            // Spread over the chip rather than the first few.
            let step = (members.len() / most).max(1);
            chosen.extend(members.iter().step_by(step).take(*most).map(|(_, s)| (group, s.clone())));
        }
        (!chosen.is_empty()).then_some(Sensors { copy_event, float_value, chosen, _client: client })
    }

    /// The average of each group that gives believable numbers.
    fn read(&self) -> Vec<Temperature> {
        let mut sums = [(0.0, 0u32); GROUPS.len()];
        for (group, service) in &self.chosen {
            // SAFETY: a live service, asked for its latest temperature; the event is ours.
            let event = unsafe { owned((self.copy_event)(service, TEMPERATURE_EVENT, 0, 0)) };
            let Some(event) = event else { continue };
            // SAFETY: a live event; a field is named by its event type in the upper half.
            let celsius = unsafe { (self.float_value)(&event, (TEMPERATURE_EVENT << 16) as i32) };
            if plausible(celsius) {
                sums[*group].0 += celsius;
                sums[*group].1 += 1;
            }
        }
        GROUPS
            .iter()
            .zip(sums)
            .filter(|(_, (_, count))| *count > 0)
            .map(|(group, (sum, count))| Temperature { name: group.0.to_owned(), celsius: sum / f64::from(count) })
            .collect()
    }
}
