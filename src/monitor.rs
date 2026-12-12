//! Live system monitor: CPU, memory, disks, network and temperatures.

use std::sync::{Arc, Mutex};
use sysinfo::{Components, Disks, Networks, System};

#[derive(Clone, Debug, Default)]
pub struct Gpu { pub name: String, pub temp: f32, pub util: f32, pub mem_used: u64, pub mem_total: u64 }

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu_name: String,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<(String, u64, u64)>,
    pub net_down: u64,
    pub net_up: u64,
    /// Sensor label and degrees Celsius. Often empty on Windows without Administrator access.
    pub temps: Vec<(String, f32)>,
    pub gpu: Option<Gpu>,
    pub uptime: u64,
}

pub struct Monitor {
    sys: System,
    nets: Networks,
    comps: Components,
    disks: Disks,
    gpu: Arc<Mutex<Option<Gpu>>>,
    ticks: u32,
}

impl Monitor {
    pub fn new() -> Self {
        let mut sys = System::new().expect("system info");
        sys.refresh_cpu_usage();
        Monitor { sys, nets: Networks::new_with_refreshed_list().expect("network info"), comps: Components::new_with_refreshed_list().expect("sensor info"), disks: Disks::new_with_refreshed_list().expect("disk info"), gpu: Arc::new(Mutex::new(None)), ticks: 0 }
    }

    pub fn sample(&mut self) -> Snapshot {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.nets.refresh(true);
        self.comps.refresh(true);
        self.disks.refresh(true);
        // nvidia-smi is a process spawn: do it off-thread every few ticks.
        if self.ticks % 3 == 0 {
            let slot = self.gpu.clone();
            std::thread::spawn(move || { *slot.lock().unwrap() = read_gpu(); });
        }
        self.ticks += 1;
        let cpus = self.sys.cpus();
        Snapshot {
            cpu_name: cpus.first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
            cpu: self.sys.global_cpu_usage(),
            cores: cpus.iter().map(|c| c.usage()).collect(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            disks: self.disks.iter().filter(|d| d.total_space() > 0).map(|d| (d.mount_point().to_string_lossy().into_owned(), d.total_space() - d.available_space(), d.total_space())).collect(),
            net_down: self.nets.iter().map(|(_, n)| n.received()).sum(),
            net_up: self.nets.iter().map(|(_, n)| n.transmitted()).sum(),
            temps: self.comps.iter().filter_map(|c| c.temperature().filter(|t| *t > 0.0).map(|t| (c.label().to_string(), t))).take(6).collect(),
            gpu: self.gpu.lock().unwrap().clone(),
            uptime: System::uptime().unwrap_or(0),
        }
    }
}

fn read_gpu() -> Option<Gpu> {
    let out = crate::engine::command("nvidia-smi")
        .args(["--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total", "--format=csv,noheader,nounits"])
        .output().ok().filter(|o| o.status.success())?;
    let line = String::from_utf8_lossy(&out.stdout);
    let f: Vec<&str> = line.lines().next()?.split(',').map(str::trim).collect();
    Some(Gpu { name: f.first()?.to_string(), temp: f.get(1)?.parse().ok()?, util: f.get(2)?.parse().ok()?, mem_used: f.get(3)?.parse::<u64>().ok()? << 20, mem_total: f.get(4)?.parse::<u64>().ok()? << 20 })
}
