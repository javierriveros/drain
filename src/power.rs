use crate::recorder::Reading;
use objc2_core_foundation::{
    CFDictionary, CFNumber, CFRetained, CFRunLoop, CFString, CFType, kCFRunLoopCommonModes,
};
use objc2_io_kit::{
    IOObjectRelease, IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList,
    IOPSGetPowerSourceDescription, IOPSNotificationCreateRunLoopSource,
    IORegistryEntryCreateCFProperty, IOServiceGetMatchingService, IOServiceMatching,
    kIOMainPortDefault,
};
use std::ffi::c_void;
use std::time::{SystemTime, UNIX_EPOCH};

type Dict = CFDictionary<CFString, CFType>;

pub fn read() -> Option<Reading> {
    let (pct, on_ac) = charge()?;
    let mut reading = Reading {
        wall: now(),
        awake: awake_secs(),
        pct,
        on_ac,
        load_mw_sum: None,
        load_count: None,
        capacity_wh: None,
    };
    add_telemetry(&mut reading);
    Some(reading)
}

pub fn on_change(callback: extern "C-unwind" fn(*mut c_void)) {
    // SAFETY: the callback ignores its context, so a null pointer is valid.
    let source =
        unsafe { IOPSNotificationCreateRunLoopSource(Some(callback), std::ptr::null_mut()) };
    if let Some(run_loop) = CFRunLoop::main() {
        run_loop.add_source(source.as_deref(), unsafe { kCFRunLoopCommonModes });
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn awake_secs() -> f64 {
    // CLOCK_UPTIME_RAW stops while the Mac sleeps.
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid timespec to write to.
    unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

fn charge() -> Option<(u8, bool)> {
    let info = IOPSCopyPowerSourcesInfo()?;
    // SAFETY: `info` is the blob these functions expect, and the list holds CF objects.
    let sources = unsafe { IOPSCopyPowerSourcesList(Some(&info))? };
    let sources = unsafe { sources.cast_unchecked::<CFType>() };
    (0..sources.len()).find_map(|i| {
        let source = sources.get(i)?;
        let d = unsafe { IOPSGetPowerSourceDescription(Some(&info), Some(&source))? };
        let d = unsafe { d.cast_unchecked::<CFString, CFType>() };
        if text(d, "Type")? != "InternalBattery" {
            return None;
        }
        let max = number(d, "Max Capacity").filter(|m| *m > 0)?;
        let pct = (number(d, "Current Capacity")? * 100 / max).clamp(0, 100) as u8;
        Some((pct, text(d, "Power Source State")? == "AC Power"))
    })
}

fn add_telemetry(reading: &mut Reading) {
    let Some(battery) = Battery::open() else {
        return;
    };
    if let (Some(mah), Some(mv)) = (
        battery
            .dict("BatteryData")
            .and_then(|d| number(&d, "AppleRawMaxCapacity")),
        battery.property("Voltage").and_then(as_number),
    ) {
        reading.capacity_wh = Some(mah as f64 * mv as f64 / 1e6).filter(|wh| *wh > 0.0);
    }
    if let Some(totals) = battery.dict("PowerTelemetryData") {
        let total = |key| number(&totals, key).and_then(|n| n.try_into().ok());
        reading.load_mw_sum = total("AccumulatedSystemLoad");
        reading.load_count = total("SystemLoadAccumulatorCount");
    }
}

struct Battery(u32);

impl Battery {
    fn open() -> Option<Self> {
        // SAFETY: the name is a valid C string, and the matching dictionary is consumed.
        let service = unsafe {
            let matching = IOServiceMatching(c"AppleSmartBattery".as_ptr())?;
            let matching = CFRetained::cast_unchecked::<CFDictionary>(matching);
            IOServiceGetMatchingService(kIOMainPortDefault, Some(matching))
        };
        (service != 0).then_some(Self(service))
    }

    fn property(&self, key: &str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_str(key);
        // SAFETY: the service stays open for as long as `self` lives.
        unsafe { IORegistryEntryCreateCFProperty(self.0, Some(&key), None, 0) }
    }

    fn dict(&self, key: &str) -> Option<CFRetained<Dict>> {
        let dict = self.property(key)?.downcast::<CFDictionary>().ok()?;
        // SAFETY: IOKit property dictionaries have string keys and CF object values.
        Some(unsafe { CFRetained::cast_unchecked::<Dict>(dict) })
    }
}

impl Drop for Battery {
    fn drop(&mut self) {
        IOObjectRelease(self.0);
    }
}

fn number(d: &Dict, key: &str) -> Option<i64> {
    d.get(&CFString::from_str(key)).and_then(as_number)
}

fn as_number(value: CFRetained<CFType>) -> Option<i64> {
    value.downcast_ref::<CFNumber>()?.as_i64()
}

fn text(d: &Dict, key: &str) -> Option<String> {
    Some(
        d.get(&CFString::from_str(key))?
            .downcast_ref::<CFString>()?
            .to_string(),
    )
}
