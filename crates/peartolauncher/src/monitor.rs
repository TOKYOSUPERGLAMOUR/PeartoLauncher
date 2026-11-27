use std::{
    collections::BTreeMap,
    io::Read,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE},
    System::{
        Performance::*,
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{CREATE_NO_WINDOW, GetProcessTimes, GetSystemTimes},
    },
};

#[derive(Debug, Default)]
pub struct GpuMetrics {
    pub name: String,
    pub load: Option<f32>,
    pub memory: Option<(u64, u64)>,
}

impl GpuMetrics {
    pub fn memory_fraction(&self) -> Option<f32> {
        self.memory.map(|(used, total)| (used as f32 / total as f32).clamp(0.0, 1.0))
    }
}

fn percent_fraction(value: f64) -> Option<f32> {
    (value.is_finite() && (0.0..=100.0).contains(&value)).then_some((value / 100.0) as f32)
}

fn memory_pair(used: u64, total: u64) -> Option<(u64, u64)> {
    (total > 0 && used <= total).then_some((used, total))
}

fn nvidia_metrics(name: &str, load: &str, used: &str, total: &str) -> GpuMetrics {
    let mib = |value: &str| value.strip_suffix(" MiB")?.trim().parse::<u64>().ok()?.checked_mul(1024 * 1024);
    GpuMetrics {
        name: name.to_owned(),
        load: load.strip_suffix('%').and_then(|v| v.trim().parse::<f64>().ok()).and_then(percent_fraction),
        memory: mib(used).zip(mib(total)).and_then(|(u, t)| memory_pair(u, t)),
    }
}

pub struct GpuStatus {
    pub summary: String,
    pub metrics: Option<GpuMetrics>,
    pub driver: Option<(u16, u16)>,
    pub cuda: Option<String>,
    pub process_vram: BTreeMap<u32, u64>,
    pub process_gpu: BTreeMap<u32, f64>,
}

impl GpuStatus {
    /// Only driver and driver-supported CUDA versions, for the sidebar.
    pub fn driver_cuda_values(&self) -> (String, String) {
        let driver = self.driver.map(|(major, minor)| format!("{major}.{minor:02}"))
            .unwrap_or_else(|| "N/D".into());
        let cuda = self.cuda.clone().unwrap_or_else(|| "N/D".into());
        (driver, cuda)
    }

    pub fn driver_message(&self, minimum: (u16, u16)) -> &'static str {
        match self.driver {
            None => "driver non rilevato",
            Some(driver) if driver >= minimum => "driver compatibile",
            Some(_) => "driver precedente alla versione richiesta",
        }
    }
}

pub fn driver_requirements(gpu: &GpuStatus, config: &peartolauncher::Config) -> Vec<String> {
    [
        ("llama-cpp-cuda-dflash2", "llama.cpp CUDA 12.4", (551, 61)),
        ("minicpm-ocr", "MiniCPM-OCR CUDA 12.4", (551, 61)),
        ("clm", "CLM encoder CUDA 12.4", (551, 61)),
        ("comfyui-portable", "ComfyUI CUDA 13.0", (580, 0)),
    ]
    .into_iter()
    .filter(|(id, _, _)| config.profiles.get(*id).is_some_and(|p| p.managed))
    .map(|(_, app, (major, minor))| {
        format!(
            "{app} · {} · requisito {major}.{minor:02}",
            gpu.driver_message((major, minor))
        )
    })
    .collect()
}

pub fn gpu() -> Receiver<GpuStatus> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(sample_gpu());
    });
    rx
}

fn sample_gpu() -> GpuStatus {
    let adapters = adapters();
    let mut counters = gpu_counters();
    let paths = [
        ("SystemRoot", "System32/nvidia-smi.exe"),
        ("ProgramFiles", "NVIDIA Corporation/NVSMI/nvidia-smi.exe"),
    ];
    let smi = paths
        .into_iter()
        .filter_map(|(key, path)| std::env::var_os(key).map(|base| PathBuf::from(base).join(path)))
        .find(|path| path.is_file());
    if let Some(smi) = smi {
        let stats = smi_output(
            &smi,
            &[
                "--query-gpu=name,driver_version,utilization.gpu,memory.used,memory.total,memory.free",
                "--format=csv,noheader",
            ],
        );
        if let Some(stats) = stats {
            let mut driver = None;
            let mut summary = Vec::new();
            let mut metrics = None;
            let cuda = smi_output(&smi, &[])
                .and_then(|text| cuda_version(&text).map(str::to_owned))
                .filter(|version| version.chars().next().is_some_and(|ch| ch.is_ascii_digit()));
            for line in stats.lines() {
                let fields: Vec<_> = line.split(',').map(str::trim).collect();
                if let [name, version, load, used, total, free] = fields.as_slice() {
                    // Use the first NVIDIA adapter consistently for both dashboard cards.
                    if metrics.is_none() {
                        metrics = Some(nvidia_metrics(name, load, used, total));
                        driver = version.split_once('.').and_then(|(major, minor)| {
                            Some((major.parse().ok()?, minor.parse().ok()?))
                        });
                    }
                    summary.push(format!(
                        "{name} · GPU {load} · VRAM {used} usati / {total} totali / {free} liberi"
                    ));
                    summary.push(format!(
                        "Driver NVIDIA {version} · CUDA supportata dal driver {}",
                        cuda.as_deref().unwrap_or("non disponibile")
                    ));
                }
            }
            if !summary.is_empty() {
                summary.extend(adapter_summaries(&adapters, &counters, true));
                if let Some(usage) = smi_output(
                    &smi,
                    &[
                        "--query-compute-apps=pid,used_gpu_memory",
                        "--format=csv,noheader,nounits",
                    ],
                ) {
                    for (pid, bytes) in compute_vram(&usage) {
                        counters.process_vram.entry(pid).or_insert(bytes);
                    }
                }
                return GpuStatus {
                    summary: summary.join("\n"),
                    metrics,
                    driver,
                    cuda,
                    process_vram: counters.process_vram,
                    process_gpu: counters.process_gpu,
                };
            }
        }
    }
    let description = if adapters.iter().any(|adapter| adapter.vendor == 0x10de) {
        "GPU NVIDIA rilevata. Driver o telemetria NVIDIA non disponibili.".to_owned()
    } else {
        "Nessuna GPU NVIDIA rilevata da Windows.".to_owned()
    };
    GpuStatus {
        summary: std::iter::once(description)
            .chain(adapter_summaries(&adapters, &counters, false))
            .collect::<Vec<_>>()
            .join("\n"),
        metrics: adapter_metrics(&adapters, &counters),
        driver: None,
        cuda: None,
        process_vram: counters.process_vram,
        process_gpu: counters.process_gpu,
    }
}

fn compute_vram(text: &str) -> BTreeMap<u32, u64> {
    let mut values = BTreeMap::<u32, u64>::new();
    for line in text.lines() {
        let Some((pid, mib)) = line.split_once(',') else {
            continue;
        };
        let (Ok(pid), Ok(mib)) = (pid.trim().parse(), mib.trim().parse::<u64>()) else {
            continue;
        };
        let bytes = values.entry(pid).or_default();
        *bytes = bytes.saturating_add(mib.saturating_mul(1024 * 1024));
    }
    values
}

fn cuda_version(text: &str) -> Option<&str> {
    ["CUDA UMD Version:", "CUDA Version:"]
        .into_iter()
        .find_map(|label| text.split_once(label)?.1.split('|').next().map(str::trim))
        .filter(|version| !version.is_empty())
}

fn smi_output(exe: &std::path::Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let output = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        output.take(256 * 1024).read_to_string(&mut text).ok()?;
        Some(text)
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return reader.join().ok()?,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

struct Adapter {
    name: String,
    luid: String,
    vendor: u32,
    dedicated: u64,
}

fn adapters() -> Vec<Adapter> {
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return Vec::new();
        };
        (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .filter(|desc| desc.Flags & 2 == 0)
            .map(|desc| {
                let end = desc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.Description.len());
                Adapter {
                    name: String::from_utf16_lossy(&desc.Description[..end]),
                    luid: format!(
                        "luid_0x{:08x}_0x{:08x}",
                        desc.AdapterLuid.HighPart as u32, desc.AdapterLuid.LowPart
                    ),
                    vendor: desc.VendorId,
                    dedicated: desc.DedicatedVideoMemory as u64,
                }
            })
            .collect()
    }
}

#[derive(Default)]
struct GpuCounters {
    adapter_vram: BTreeMap<String, u64>,
    adapter_gpu: BTreeMap<String, f64>,
    process_vram: BTreeMap<u32, u64>,
    process_gpu: BTreeMap<u32, f64>,
}

// DXGI/PDH fallback: prefer the adapter with the most dedicated memory.
fn adapter_metrics(adapters: &[Adapter], counters: &GpuCounters) -> Option<GpuMetrics> {
    let a = adapters.iter().max_by_key(|a| a.dedicated)?;
    Some(GpuMetrics {
        name: a.name.clone(),
        load: counters.adapter_gpu.get(&a.luid).copied().and_then(percent_fraction),
        memory: counters.adapter_vram.get(&a.luid).copied().and_then(|u| memory_pair(u, a.dedicated)),
    })
}

fn adapter_summaries(
    adapters: &[Adapter],
    counters: &GpuCounters,
    omit_nvidia: bool,
) -> Vec<String> {
    adapters
        .iter()
        .filter(|a| !omit_nvidia || a.vendor != 0x10de)
        .map(|a| {
            let gpu = counters
                .adapter_gpu
                .get(&a.luid)
                .map(|v| format!("{v:.0}%"))
                .unwrap_or_else(|| "non disponibile".into());
            let gib = |n: u64| n as f64 / 1_073_741_824.0;
            let memory = match counters.adapter_vram.get(&a.luid) {
                Some(&used) if a.dedicated > 0 => format!(
                    "{:.1} GiB usati / {:.1} GiB totali / {:.1} GiB liberi",
                    gib(used),
                    gib(a.dedicated),
                    gib(a.dedicated.saturating_sub(used))
                ),
                _ => format!(
                    "{:.1} GiB totali · uso e disponibilità non rilevati",
                    gib(a.dedicated)
                ),
            };
            format!("{} · GPU {gpu} · VRAM {memory}", a.name)
        })
        .collect()
}

struct CounterQuery(PDH_HQUERY);

impl Drop for CounterQuery {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.0);
        }
    }
}

impl CounterQuery {
    fn add(&self, path: &str) -> PDH_HCOUNTER {
        let mut handle = std::ptr::null_mut();
        let path = crate::workspace::wide(path);
        if unsafe { PdhAddEnglishCounterW(self.0, path.as_ptr(), 0, &mut handle) } == 0 {
            handle
        } else {
            std::ptr::null_mut()
        }
    }
}

fn gpu_counters() -> GpuCounters {
    let mut handle = std::ptr::null_mut();
    if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut handle) } != 0 {
        return GpuCounters::default();
    }
    let query = CounterQuery(handle);
    let adapters = query.add(r"\GPU Adapter Memory(*)\Dedicated Usage");
    let processes = query.add(r"\GPU Process Memory(*)\Dedicated Usage");
    let engines = query.add(r"\GPU Engine(*)\Utilization Percentage");
    unsafe {
        PdhCollectQueryData(query.0);
    }
    if !engines.is_null() {
        std::thread::sleep(Duration::from_millis(250));
        unsafe {
            PdhCollectQueryData(query.0);
        }
    }
    let mut counts = GpuCounters::default();
    for (name, value) in counter_items(adapters) {
        if let Some((luid, _)) = name.split_once("_phys_") {
            *counts.adapter_vram.entry(luid.into()).or_default() += value as u64;
        }
    }
    for (name, value) in counter_items(processes) {
        if let Some((pid, _)) = gpu_process_instance(&name) {
            *counts.process_vram.entry(pid).or_default() += value as u64;
        }
    }
    let mut engine_totals = BTreeMap::<String, f64>::new();
    for (name, value) in counter_items(engines) {
        if let Some((pid, engine)) = gpu_process_instance(&name) {
            let load = counts.process_gpu.entry(pid).or_default();
            *load = load.max(value);
            *engine_totals.entry(engine.into()).or_default() += value;
        }
    }
    for (engine, value) in engine_totals {
        if let Some((luid, _)) = engine.split_once("_phys_") {
            let load = counts.adapter_gpu.entry(luid.into()).or_default();
            *load = load.max(value.min(100.0));
        }
    }
    counts
}

fn gpu_process_instance(name: &str) -> Option<(u32, &str)> {
    let (pid, instance) = name.strip_prefix("pid_")?.split_once('_')?;
    Some((pid.parse().ok()?, instance))
}

fn counter_items(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    if counter.is_null() {
        return Vec::new();
    }
    unsafe {
        let (mut bytes, mut count) = (0, 0);
        if PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut bytes,
            &mut count,
            std::ptr::null_mut(),
        ) != PDH_MORE_DATA
        {
            return Vec::new();
        }
        let item_size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let mut buffer =
            vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(item_size)];
        if PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut bytes,
            &mut count,
            buffer.as_mut_ptr(),
        ) != 0
        {
            return Vec::new();
        }
        buffer
            .iter()
            .take(count as usize)
            .filter_map(|item| {
                if !matches!(item.FmtValue.CStatus, 0 | 1) || item.szName.is_null() {
                    return None;
                }
                let value = item.FmtValue.Anonymous.doubleValue;
                if !value.is_finite() || value < 0.0 {
                    return None;
                }
                Some((
                    windows::core::PCWSTR(item.szName)
                        .to_string()
                        .ok()?
                        .to_ascii_lowercase(),
                    value,
                ))
            })
            .collect()
    }
}

pub fn memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some((
        status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        status.ullTotalPhys,
    ))
}

fn ticks(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

pub fn cpu() -> Option<(u64, u64)> {
    unsafe {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        (GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0)
            .then_some((ticks(idle), ticks(kernel) + ticks(user)))
    }
}

// GetSystemTimes includes idle time in kernel time. Reject a reset or a
// zero-duration sample rather than displaying a fabricated percentage.
pub fn cpu_fraction(previous: (u64, u64), current: (u64, u64)) -> Option<f32> {
    let total = current.1.checked_sub(previous.1)?;
    let idle = current.0.checked_sub(previous.0)?;
    if total == 0 || idle > total { return None; }
    Some(1.0 - idle as f32 / total as f32)
}

#[test]
fn cpu_fraction_requires_two_consistent_samples() {
    assert_eq!(cpu_fraction((100, 200), (150, 300)), Some(0.5));
    assert_eq!(cpu_fraction((100, 200), (100, 300)), Some(1.0));
    assert_eq!(cpu_fraction((100, 200), (200, 300)), Some(0.0));
    assert_eq!(cpu_fraction((100, 200), (100, 200)), None);
    assert_eq!(cpu_fraction((100, 200), (99, 300)), None);
    assert_eq!(cpu_fraction((100, 200), (250, 300)), None);
}

pub fn process(handle: HANDLE) -> (Option<u64>, Option<u64>) {
    unsafe {
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let cpu = (GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0)
            .then_some(ticks(kernel) + ticks(user));
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let ram = (GetProcessMemoryInfo(
            handle,
            &mut counters,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ) != 0)
            .then_some(counters.WorkingSetSize as u64);
        (cpu, ram)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WDDM 2 GPU counters"]
    fn windows_gpu_counters_report_real_adapter_memory() {
        let counters = gpu_counters();
        assert!(
            adapters()
                .iter()
                .any(|adapter| counters.adapter_vram.contains_key(&adapter.luid))
        );
        assert!(!counters.process_vram.is_empty());
        assert!(!counters.adapter_gpu.is_empty());
    }

    #[test]
    fn process_and_system_counters_are_available() {
        let (cpu_time, resident) =
            process(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() });
        assert!(cpu_time.is_some());
        assert!(resident.is_some_and(|bytes| bytes != 0));
        assert!(cpu().is_some());
        assert!(memory().is_some_and(|(used, total)| used <= total && total > 0));
    }

    #[test]
    fn absent_and_old_drivers_have_distinct_diagnostics() {
        for (driver, expected) in [
            (None, "driver non rilevato"),
            (Some((551, 60)), "driver precedente alla versione richiesta"),
            (Some((551, 61)), "driver compatibile"),
        ] {
            let status = GpuStatus {
                summary: String::new(),
                metrics: None,
                driver,
                cuda: None,
                process_vram: BTreeMap::new(),
                process_gpu: BTreeMap::new(),
            };
            assert_eq!(status.driver_message((551, 61)), expected);
        }
    }

    #[test]
    fn driver_footer_does_not_repeat_gpu_and_vram_metrics() {
        let mut status = GpuStatus {
            summary: "RTX 3090 · GPU 16% · VRAM 2240 MiB".into(),
            metrics: Some(nvidia_metrics("RTX 3090", "16 %", "2240 MiB", "24576 MiB")),
            driver: Some((616, 56)),
            cuda: Some("13.4".into()),
            process_vram: BTreeMap::new(),
            process_gpu: BTreeMap::new(),
        };
        assert_eq!(status.driver_cuda_values(), (String::from("616.56"), String::from("13.4")));
        status.driver = None;
        status.cuda = None;
        assert_eq!(status.driver_cuda_values(), (String::from("N/D"), String::from("N/D")));
    }

    #[test]
    fn dashboard_nvidia_metrics_use_real_load_and_memory_units() {
        let m = nvidia_metrics("RTX 3090", "2 %", "2071 MiB", "24576 MiB");
        assert_eq!(m.name, "RTX 3090");
        assert_eq!(m.load, Some(0.02));
        assert_eq!(m.memory, Some((2071 * 1024 * 1024, 24576 * 1024 * 1024)));
        assert!((m.memory_fraction().unwrap() - 2071.0 / 24576.0).abs() < 0.00001);
        let missing = nvidia_metrics("GPU", "[N/A]", "[N/A]", "0 MiB");
        assert_eq!(missing.load, None);
        assert_eq!(missing.memory_fraction(), None);
        assert_eq!(nvidia_metrics("GPU", "0 %", "0 MiB", "1 MiB").load, Some(0.0));
        assert_eq!(nvidia_metrics("GPU", "101 %", "2 MiB", "1 MiB").memory, None);
        assert_eq!(percent_fraction(f64::NAN), None);
    }

    #[test]
    fn dashboard_fallback_uses_same_adapter_for_gpu_and_vram() {
        let adapters = vec![
            Adapter { name: "integrated".into(), luid: "i".into(), vendor: 0x8086, dedicated: 128 },
            Adapter { name: "discrete".into(), luid: "d".into(), vendor: 0x1002, dedicated: 1024 },
        ];
        let mut c = GpuCounters::default();
        c.adapter_gpu.insert("i".into(), 50.0);
        c.adapter_gpu.insert("d".into(), 25.0);
        c.adapter_vram.insert("d".into(), 256);
        let m = adapter_metrics(&adapters, &c).unwrap();
        assert_eq!(m.name, "discrete");
        assert_eq!(m.load, Some(0.25));
        assert_eq!(m.memory_fraction(), Some(0.25));
        assert!(adapter_metrics(&[], &c).is_none());
    }

    #[test]
    fn reads_legacy_and_current_nvidia_smi_cuda_fields() {
        assert_eq!(cuda_version("| CUDA Version: 12.4 |"), Some("12.4"));
        assert_eq!(cuda_version("| CUDA UMD Version: 13.4 |"), Some("13.4"));
        assert_eq!(cuda_version("| Driver Version: 616.56 |"), None);
    }
}
