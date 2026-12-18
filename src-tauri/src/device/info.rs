use serde::Serialize;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

/// Static facts about this machine shown on the dashboard.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub host_name: String,
    pub os_version: String,
    pub cpu: String,
    pub cpu_cores: usize,
    pub total_memory_bytes: u64,
}

impl SystemInfo {
    pub fn collect() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        );
        let cpu = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown CPU".into());
        Self {
            host_name: system_host_name(),
            os_version: System::long_os_version()
                .unwrap_or_else(|| std::env::consts::OS.to_string()),
            cpu,
            cpu_cores: sys.cpus().len(),
            total_memory_bytes: sys.total_memory(),
        }
    }
}

/// Windows computer name (NetBIOS/DNS host name).
pub fn system_host_name() -> String {
    gethostname::gethostname()
        .to_string_lossy()
        .trim()
        .to_string()
}
