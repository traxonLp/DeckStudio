//! Load of this computer for the small window and for displays (`system` source): CPU and RAM (win.rs) and the
//! graphics card.
//!
//! GPU load comes from the Windows performance counters Task Manager uses (`GPU Engine`): one value per process
//! and engine (3D, copy, video decode …) of every card. The load of a card is its busiest engine. A PC with
//! integrated graphics has two cards, so the values must be told apart (by the adapter's LUID): the user picks
//! the card (`gpu` in config.json), without a choice it is the dedicated one.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};
use windows::Win32::Graphics::DXCore::{
    DXCORE_ADAPTER_ATTRIBUTE_D3D11_GRAPHICS, DXCoreAdapterProperty, DXCoreHardwareID, DedicatedAdapterMemory,
    DriverDescription, HardwareID, IDXCoreAdapter, IDXCoreAdapterFactory, IDXCoreAdapterList, InstanceLuid, IsHardware,
    IsIntegrated,
};
use windows::core::{GUID, HRESULT, Interface};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Performance as pdh;

use crate::win::wide;

/// How often to look for changed adapters (a driver update or reset gives a card a new LUID).
const RELIST: Duration = Duration::from_secs(30);
/// GPU counters run on for this long after a display last asked for them.
const WANTED: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub struct Gpu {
    /// stays the same over restarts: PCI ids, plus `#n` for the second of two identical cards
    pub id: String,
    pub name: String,
    pub integrated: bool,
    memory: u64,
    /// as in the counter names: `0x00000000_0x0000d3f5`
    luid: String,
}

type CreateFactory = unsafe extern "system" fn(*const GUID, *mut *mut core::ffi::c_void) -> HRESULT;

/// `DXCoreCreateAdapterFactory`, looked up at run time: Windows 10 before 2004 has no dxcore.dll, and an import
/// would keep deckd from starting there.
fn create_factory() -> Option<CreateFactory> {
    static F: OnceLock<Option<CreateFactory>> = OnceLock::new();
    *F.get_or_init(|| unsafe {
        let dll = LoadLibraryExW(wide("dxcore.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if dll.is_null() {
            return None;
        }
        let f = GetProcAddress(dll, c"DXCoreCreateAdapterFactory".as_ptr().cast())?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFactory>(f))
    })
}

/// A fixed-size property. `T` must be plain data of the size DXCore documents for it.
fn prop<T: Copy + Default>(a: &IDXCoreAdapter, p: DXCoreAdapterProperty) -> Option<T> {
    let mut v = T::default();
    unsafe { a.GetProperty(p, size_of::<T>(), (&mut v as *mut T).cast()) }.ok()?;
    Some(v)
}

fn describe(a: &IDXCoreAdapter) -> Option<Gpu> {
    if prop::<u8>(a, IsHardware)? == 0 {
        return None; // "Microsoft Basic Render Driver"
    }
    let mut name = vec![0u8; unsafe { a.GetPropertySize(DriverDescription) }.ok()?];
    unsafe { a.GetProperty(DriverDescription, name.len(), name.as_mut_ptr().cast()) }.ok()?;
    let name = String::from_utf8_lossy(&name).trim_end_matches('\0').trim().to_string();
    let hw: DXCoreHardwareID = prop(a, HardwareID)?;
    let [low, high]: [u32; 2] = prop(a, InstanceLuid)?;
    Some(Gpu {
        id: format!("{:04x}:{:04x}:{:08x}:{:02x}", hw.vendorID, hw.deviceID, hw.subSysID, hw.revision),
        name,
        integrated: prop::<u8>(a, IsIntegrated)? != 0,
        memory: prop(a, DedicatedAdapterMemory).unwrap_or(0),
        luid: format!("0x{high:08x}_0x{low:08x}"),
    })
}

/// The graphics cards of this computer (empty if Windows can not tell).
pub fn gpus() -> Vec<Gpu> {
    let list = || -> Option<IDXCoreAdapterList> {
        let mut p = std::ptr::null_mut();
        unsafe {
            create_factory()?(&IDXCoreAdapterFactory::IID, &mut p).ok().ok()?;
            IDXCoreAdapterFactory::from_raw(p).CreateAdapterList(&[DXCORE_ADAPTER_ATTRIBUTE_D3D11_GRAPHICS]).ok()
        }
    };
    let Some(list) = list() else { return Vec::new() };
    let mut out: Vec<Gpu> = (0..unsafe { list.GetAdapterCount() })
        .filter_map(|i| describe(&unsafe { list.GetAdapter::<IDXCoreAdapter>(i) }.ok()?))
        .collect();
    let mut seen: HashMap<String, u32> = HashMap::new();
    for g in &mut out {
        let n = seen.entry(g.id.clone()).or_default();
        *n += 1;
        if *n > 1 {
            g.id += &format!("#{n}");
        }
    }
    out
}

/// The card the user picked, else the dedicated one with the most memory.
fn choose<'a>(gpus: &'a [Gpu], want: &str) -> Option<&'a Gpu> {
    gpus.iter().find(|g| g.id == want).or_else(|| gpus.iter().max_by_key(|g| (!g.integrated, g.memory)))
}

/// For the selection in the editor: every card, and the one in use without a choice.
pub fn gpu_list() -> Value {
    let l = gpus();
    json!({
        "gpus": l.iter().map(|g| json!({"id": g.id, "name": g.name, "integrated": g.integrated})).collect::<Vec<_>>(),
        "auto": choose(&l, "").map(|g| g.id.clone()),
    })
}

/// Card and engine of a counter instance: `pid_4_luid_0x00000000_0x0000D3F5_phys_0_eng_3_engtype_3D`.
fn engine(instance: &str) -> Option<(&str, &str)> {
    let (luid, rest) = instance.split_once("luid_")?.1.split_once("_phys_")?;
    Some((luid, rest.split_once("_engtype").map_or(rest, |(e, _)| e)))
}

/// Load in percent: per engine the sum over all processes, of these the highest. `luid` None: of all cards.
fn busiest<'a>(samples: impl Iterator<Item = (&'a str, f64)>, luid: Option<&str>) -> i64 {
    let mut sum: HashMap<(&str, &str), f64> = HashMap::new();
    for (name, v) in samples {
        if let Some((l, e)) = engine(name)
            && luid.is_none_or(|x| x.eq_ignore_ascii_case(l))
        {
            *sum.entry((l, e)).or_default() += v;
        }
    }
    sum.values().fold(0.0f64, |a, b| a.max(*b)).round().clamp(0.0, 100.0) as i64
}

struct Query {
    query: isize,
    counter: isize,
}

impl Query {
    fn open() -> Option<Query> {
        let mut q = Query { query: 0, counter: 0 };
        // the English name works in every Windows language; `*` follows new processes on its own
        let path = wide(r"\GPU Engine(*)\Utilization Percentage");
        unsafe {
            if pdh::PdhOpenQueryW(std::ptr::null(), 0, &mut q.query) != 0 {
                return None;
            }
            // from here on Drop closes the query
            (pdh::PdhAddEnglishCounterW(q.query, path.as_ptr(), 0, &mut q.counter) == 0).then_some(q)
        }
    }

    fn collect(&self) -> bool {
        unsafe { pdh::PdhCollectQueryData(self.query) == 0 }
    }

    fn load(&self, luid: Option<&str>) -> Option<i64> {
        let (mut size, mut n) = (0u32, 0u32);
        let get = |size: &mut u32, n: &mut u32, buf: *mut pdh::PDH_FMT_COUNTERVALUE_ITEM_W| unsafe {
            pdh::PdhGetFormattedCounterArrayW(self.counter, pdh::PDH_FMT_DOUBLE, size, n, buf)
        };
        if get(&mut size, &mut n, std::ptr::null_mut()) != pdh::PDH_MORE_DATA {
            return None;
        }
        // items first, their names behind them in the same buffer
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<pdh::PDH_FMT_COUNTERVALUE_ITEM_W>();
        if get(&mut size, &mut n, items) != 0 {
            return None;
        }
        let samples: Vec<(String, f64)> = unsafe { std::slice::from_raw_parts(items, n as usize) }
            .iter()
            .filter(|i| matches!(i.FmtValue.CStatus, pdh::PDH_CSTATUS_VALID_DATA | pdh::PDH_CSTATUS_NEW_DATA))
            .map(|i| unsafe {
                let len = (0..).take_while(|&k| *i.szName.add(k) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len));
                (name, i.FmtValue.Anonymous.doubleValue)
            })
            .collect();
        Some(busiest(samples.iter().map(|(n, v)| (n.as_str(), *v)), luid))
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe { pdh::PdhCloseQuery(self.query) };
        }
    }
}

/// GPU load, measured between two calls of `sample`.
#[derive(Default)]
pub struct GpuMeter {
    query: Option<Query>,
    gpus: Vec<Gpu>,
    listed: Option<Instant>,
}

impl GpuMeter {
    /// Load and name of the card `want` (see `choose`). None right after the start: a rate needs two samples.
    pub fn sample(&mut self, want: &str) -> Option<(i64, String)> {
        if self.listed.is_none_or(|t| t.elapsed() > RELIST) {
            self.gpus = gpus();
            self.listed = Some(Instant::now());
        }
        let Some(q) = &self.query else {
            self.query = Query::open().filter(Query::collect);
            return None;
        };
        if !q.collect() {
            self.query = None;
            return None;
        }
        let g = choose(&self.gpus, want);
        Some((q.load(g.map(|g| g.luid.as_str()))?, g.map(|g| g.name.clone()).unwrap_or_default()))
    }

    /// Nobody shows the load: close the counters (collecting them for every process costs CPU time).
    pub fn stop(&mut self) {
        self.query = None;
    }
}

/// Last measured values, for `system` sources.
#[derive(Debug, Clone, Default)]
pub struct Load {
    pub cpu: Option<i64>,
    pub ram: Option<i64>,
    pub gpu: Option<(i64, String)>,
}

static LOAD: Mutex<(Load, Option<Instant>)> = Mutex::new((Load { cpu: None, ram: None, gpu: None }, None));

pub fn publish(l: Load) {
    LOAD.lock().0 = l;
}

/// Did a display ask for the load recently?
pub fn wanted() -> bool {
    LOAD.lock().1.is_some_and(|t| t.elapsed() < WANTED)
}

/// Data of a `system` source.
pub fn read() -> Value {
    let mut l = LOAD.lock();
    l.1 = Some(Instant::now());
    let (gpu, name) = l.0.gpu.clone().unzip();
    json!({"cpu": l.0.cpu, "ram": l.0.ram, "gpu": gpu, "gpu_name": name})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(id: &str, integrated: bool, memory: u64) -> Gpu {
        Gpu { id: id.into(), name: id.into(), integrated, memory, luid: String::new() }
    }

    #[test]
    fn dedicated_card_unless_chosen() {
        // integrated graphics can have more "dedicated" memory (reserved in the BIOS) than a small card
        let l = [gpu("igpu", true, 16 << 30), gpu("small", false, 2 << 30), gpu("big", false, 8 << 30)];
        assert_eq!(choose(&l, "").unwrap().id, "big");
        assert_eq!(choose(&l, "igpu").unwrap().id, "igpu");
        assert_eq!(choose(&l, "removed").unwrap().id, "big");
        assert_eq!(choose(&l[..1], "").unwrap().id, "igpu");
        assert!(choose(&[], "").is_none());
    }

    #[test]
    fn load_is_the_busiest_engine_of_one_card() {
        let (a, b) = ("0x00000000_0x0000D3F5", "0x00000000_0x00011111");
        let s = [
            (format!("pid_4_luid_{a}_phys_0_eng_0_engtype_3D"), 30.4),
            (format!("pid_9_luid_{a}_phys_0_eng_0_engtype_3D"), 25.0),
            (format!("pid_9_luid_{a}_phys_0_eng_3_engtype_VideoDecode"), 40.0),
            (format!("pid_9_luid_{b}_phys_0_eng_0_engtype_3D"), 90.0),
            ("nonsense".to_string(), 99.0),
        ];
        let load = |luid| busiest(s.iter().map(|(n, v)| (n.as_str(), *v)), luid);
        assert_eq!(load(Some("0x00000000_0x0000d3f5")), 55);
        assert_eq!(load(Some(b)), 90);
        assert_eq!(load(None), 90);
        assert_eq!(load(Some("0x0_0x0")), 0);
    }

    /// Against the real counters and cards: `cargo test -p deckd gpu_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn gpu_live() {
        println!("{:#?}", gpus());
        let mut m = GpuMeter::default();
        for _ in 0..5 {
            println!("{:?}", m.sample(""));
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
