//! プロセスとその子孫のメモリ
//!
//! 目標と比べるのは**フットプリント**（そのプロセスだけが使うメモリ。§7-1、§8 の A4）。
//! - macOS: phys_footprint（アクティビティモニタの「メモリ」）。`proc_pid_rusage` で取る
//! - Windows: プライベートなワーキングセット（タスクマネージャーの「メモリ」）。`K32GetProcessMemoryInfo` で取る
//! - そのほか（Linux など）: 取れないので RSS で代える
//!
//! 参考に RSS（Windows はワーキングセット）も取る。ほかのプロセスと共有するシステムのライブラリの分を含む。
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub struct ProcMem {
    pub name: String,
    /// フットプリント（取れなければ RSS）
    pub bytes: u64,
    /// RSS（Windows はワーキングセット）
    pub rss: u64,
}

/// 目標と比べる値の呼び名
pub const METRIC: &str = if cfg!(any(target_os = "macos", windows)) { "フットプリント" } else { "RSS" };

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
            Some(proc_mem(*p, pr.name().to_string_lossy().into_owned(), pr.memory()))
        })
        .collect()
}

/// 1 つのプロセスのメモリ
pub fn one(pid: u32) -> Option<ProcMem> {
    let Ok(mut sys) = System::new() else { return None };
    let p = Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, ProcessRefreshKind::nothing().with_memory());
    let pr = sys.process(p)?;
    Some(proc_mem(pid, pr.name().to_string_lossy().into_owned(), pr.memory()))
}

fn proc_mem(pid: u32, name: String, rss: u64) -> ProcMem {
    ProcMem { name, bytes: footprint(pid).unwrap_or(rss), rss }
}

pub fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / 1024.0 / 1024.0)
}

#[cfg(target_os = "macos")]
fn footprint(pid: u32) -> Option<u64> {
    use std::ffi::{c_int, c_void};
    // <sys/resource.h> の rusage_info_v2 の先頭。phys_footprint は 8 番目の u64
    #[repr(C)]
    struct RusageInfoV2 {
        uuid: [u8; 16],
        // user_time, system_time, pkg_idle_wkups, interrupt_wkups, pageins, wired_size, resident_size,
        // phys_footprint, ……（v2 は全部で 21 個。余裕を持たせる）
        v: [u64; 32],
    }
    const RUSAGE_INFO_V2: c_int = 2;
    unsafe extern "C" {
        // libproc（libSystem に含まれる）
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }
    let mut info = RusageInfoV2 { uuid: [0; 16], v: [0; 32] };
    // SAFETY: info は rusage_info_v2 より大きい。カーネルは v2 の大きさだけ書く
    let r = unsafe { proc_pid_rusage(pid as c_int, RUSAGE_INFO_V2, (&raw mut info).cast()) };
    (r == 0).then_some(info.v[7])
}

#[cfg(windows)]
fn footprint(pid: u32) -> Option<u64> {
    use std::ffi::c_void;
    // <psapi.h> の PROCESS_MEMORY_COUNTERS_EX2（Windows 10 1809 から）
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
        private_working_set_size: usize,
        shared_commit_usage: u64,
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn K32GetProcessMemoryInfo(h: *mut c_void, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters { cb: size_of::<Counters>() as u32, ..Default::default() };
    // SAFETY: ハンドルは使い終わったら閉じる。c の大きさは cb で渡す
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = K32GetProcessMemoryInfo(h, &mut c, c.cb);
        CloseHandle(h);
        // 古い Windows は EX2 を知らず、private_working_set_size が 0 のまま返ることがある
        (ok != 0 && c.private_working_set_size != 0).then_some(c.private_working_set_size as u64)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn footprint(_pid: u32) -> Option<u64> {
    None
}
