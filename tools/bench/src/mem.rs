//! プロセスとその子孫のメモリ（macOS / Linux は RSS、Windows はワーキングセット）
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub struct ProcMem {
    pub name: String,
    pub bytes: u64,
}

/// root とその子孫、それに extra のプロセスのメモリ
pub fn tree(root: u32, extra: &[u32]) -> Vec<ProcMem> {
    let Ok(mut sys) = System::new() else { return vec![] };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let procs = sys.processes();
    let mut want: Vec<u32> = vec![root];
    let mut i = 0;
    while i < want.len() {
        let p = want[i];
        for (pid, pr) in procs {
            if pr.parent() == Some(Pid::from_u32(p)) && !want.contains(&pid.as_u32()) {
                want.push(pid.as_u32());
            }
        }
        i += 1;
    }
    for e in extra {
        if !want.contains(e) {
            want.push(*e);
        }
    }
    want.iter()
        .filter_map(|p| {
            let pr = procs.get(&Pid::from_u32(*p))?;
            Some(ProcMem { name: pr.name().to_string_lossy().into_owned(), bytes: pr.memory() })
        })
        .collect()
}

/// 1 つのプロセスのメモリ
pub fn one(pid: u32) -> Option<ProcMem> {
    let Ok(mut sys) = System::new() else { return None };
    let p = Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, ProcessRefreshKind::nothing().with_memory());
    let pr = sys.process(p)?;
    Some(ProcMem { name: pr.name().to_string_lossy().into_owned(), bytes: pr.memory() })
}

pub fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / 1024.0 / 1024.0)
}
