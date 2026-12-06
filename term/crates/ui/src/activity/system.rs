//! The machine as the Activity page shows it: CPU (each core and a short
//! history), memory, disks, network rates, load and uptime, and what each
//! terminal's programs use. Sampled off the UI thread while the page shows.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use sysinfo::{Disks, Networks, Pid, ProcessesToUpdate, System};

/// CPU samples kept for the history graph.
pub const HISTORY: usize = 60;

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub cpu_name: String,
    /// GHz of the first core.
    pub cpu_ghz: f32,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub history: VecDeque<f32>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// (mount point, used, total).
    pub disks: Vec<(String, u64, u64)>,
    /// Bytes per second.
    pub received: u64,
    pub sent: u64,
    pub load: [f64; 3],
    pub uptime_secs: u64,
    /// pid → (CPU %, memory) of the process and everything it started.
    pub trees: HashMap<u32, (f32, u64)>,
    /// pid → name of the busiest program in that tree.
    pub busiest: HashMap<u32, String>,
}

pub struct Sampler {
    system: System,
    networks: Networks,
    disks: Disks,
    last: Option<Instant>,
    history: VecDeque<f32>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            system: System::new(),
            networks: Networks::new_with_refreshed_list(),
            disks: Disks::new_with_refreshed_list(),
            last: None,
            history: VecDeque::with_capacity(HISTORY),
        }
    }
}

/// Disks worth showing: the system volume and mounted drives, not the
/// macOS system snapshots and helper volumes.
fn shown_mount(mount: &str) -> bool {
    mount == "/"
        || (mount.starts_with("/Volumes/") && !mount.contains("Recovery"))
        || mount.starts_with("/home")
        || mount.starts_with("/mnt/")
        || mount.starts_with("/media/")
}

impl Sampler {
    /// Takes a sample. `roots`: the terminals' shell pids.
    pub fn sample(&mut self, roots: &[u32]) -> Snapshot {
        let system = &mut self.system;
        system.refresh_cpu_all();
        system.refresh_memory();
        system.refresh_processes(ProcessesToUpdate::All);
        self.networks.refresh();
        let elapsed = self
            .last
            .replace(Instant::now())
            .map_or(1., |t| t.elapsed().as_secs_f64().max(0.1));
        if self.disks.list().is_empty() || self.history.len().is_multiple_of(30) {
            self.disks.refresh_list();
        } else {
            self.disks.refresh();
        }
        let cpu = system.global_cpu_usage();
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(cpu);
        let (received, sent) = self.networks.iter().fold((0, 0), |(r, s), (_, data)| {
            (r + data.received(), s + data.transmitted())
        });
        let mut disks: Vec<(String, u64, u64)> = self
            .disks
            .list()
            .iter()
            .map(|d| {
                let mount = d.mount_point().to_string_lossy().into_owned();
                let total = d.total_space();
                (mount, total.saturating_sub(d.available_space()), total)
            })
            .filter(|(mount, _, total)| *total > 0 && shown_mount(mount))
            .collect();
        disks.sort();
        disks.dedup_by(|a, b| a.0 == b.0);
        let load = System::load_average();
        let (trees, busiest) = process_trees(system, roots);
        Snapshot {
            cpu_name: system
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_owned())
                .unwrap_or_default(),
            cpu_ghz: system
                .cpus()
                .first()
                .map_or(0., |c| c.frequency() as f32 / 1000.),
            cpu,
            cores: system.cpus().iter().map(|c| c.cpu_usage()).collect(),
            history: self.history.clone(),
            memory_used: system.used_memory(),
            memory_total: system.total_memory(),
            swap_used: system.used_swap(),
            swap_total: system.total_swap(),
            disks,
            received: (received as f64 / elapsed) as u64,
            sent: (sent as f64 / elapsed) as u64,
            load: [load.one, load.five, load.fifteen],
            uptime_secs: System::uptime(),
            trees,
            busiest,
        }
    }
}

type Trees = (HashMap<u32, (f32, u64)>, HashMap<u32, String>);

/// What each root and its descendants use, and its busiest program.
fn process_trees(system: &System, roots: &[u32]) -> Trees {
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, process) in system.processes() {
        if let Some(parent) = process.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    let mut trees = HashMap::new();
    let mut busiest = HashMap::new();
    for &root in roots {
        let mut stack = vec![Pid::from_u32(root)];
        let (mut cpu, mut memory) = (0f32, 0u64);
        let mut top: Option<(f32, String)> = None;
        while let Some(pid) = stack.pop() {
            let Some(process) = system.process(pid) else {
                continue;
            };
            cpu += process.cpu_usage();
            memory += process.memory();
            if pid.as_u32() != root && top.as_ref().is_none_or(|t| process.cpu_usage() > t.0) {
                top = Some((
                    process.cpu_usage(),
                    process.name().to_string_lossy().into_owned(),
                ));
            }
            stack.extend(children.get(&pid).into_iter().flatten().copied());
        }
        trees.insert(root, (cpu, memory));
        if let Some((_, name)) = top {
            busiest.insert(root, name);
        }
    }
    (trees, busiest)
}

/// `93784` → `1d 2h 3m`.
pub fn uptime(secs: u64) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    match days {
        0 => format!("{hours:02}:{minutes:02}"),
        _ => format!("{days}d {hours}h {minutes}m"),
    }
}
