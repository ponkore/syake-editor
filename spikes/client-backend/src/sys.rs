//! OS ごとの小さな処理（メモリ、プロセス）。

/// (現在の RSS, 最大の RSS) バイト。取れないものは 0。
pub fn rss() -> (u64, u64) {
    imp::rss()
}

pub fn pid_alive(pid: u32) -> bool {
    imp::pid_alive(pid)
}

/// 強制終了（クラッシュの代わり）
pub fn kill_hard(pid: u32) -> bool {
    imp::kill_hard(pid)
}

/// Windows: ジョブオブジェクトに入っているか、入っていればその設定（None は Unix）
pub fn job_info() -> Option<String> {
    imp::job_info()
}

pub fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0))
}

#[cfg(unix)]
mod imp {
    pub fn rss() -> (u64, u64) {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        let peak = if cfg!(target_os = "macos") { ru.ru_maxrss as u64 } else { ru.ru_maxrss as u64 * 1024 };
        (current(), peak)
    }

    #[cfg(target_os = "macos")]
    fn current() -> u64 {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        let n = unsafe {
            libc::proc_pidinfo(std::process::id() as i32, libc::PROC_PIDTASKINFO, 0, &mut info as *mut _ as *mut _, size)
        };
        if n == size { info.pti_resident_size } else { 0 }
    }

    #[cfg(not(target_os = "macos"))]
    fn current() -> u64 {
        std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
            .map(|pages| pages * 4096)
            .unwrap_or(0)
    }

    pub fn pid_alive(pid: u32) -> bool {
        // 自分の子なら回収する（終わった子はゾンビとして残り、kill(0) が成功してしまう）
        unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) };
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    pub fn kill_hard(pid: u32) -> bool {
        unsafe { libc::kill(pid as i32, libc::SIGKILL) == 0 }
    }

    pub fn job_info() -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::*;

    pub fn rss() -> (u64, u64) {
        let mut c = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe {
            GetProcessMemoryInfo(GetCurrentProcess(), &mut c, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
        };
        if ok.is_ok() { (c.WorkingSetSize as u64, c.PeakWorkingSetSize as u64) } else { (0, 0) }
    }

    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<HANDLE> {
        unsafe { OpenProcess(access, false, pid).ok() }
    }

    pub fn pid_alive(pid: u32) -> bool {
        let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(h, &mut code) }.is_ok();
        unsafe {
            let _ = CloseHandle(h);
        }
        ok && code == 259 // STILL_ACTIVE
    }

    pub fn kill_hard(pid: u32) -> bool {
        let Some(h) = open(pid, PROCESS_TERMINATE) else { return false };
        let ok = unsafe { TerminateProcess(h, 1) }.is_ok();
        unsafe {
            let _ = CloseHandle(h);
        }
        ok
    }

    pub fn job_info() -> Option<String> {
        use windows::Win32::System::JobObjects::*;
        let mut r = windows::core::BOOL(0);
        unsafe { IsProcessInJob(GetCurrentProcess(), None, &mut r) }.ok()?;
        if !r.as_bool() {
            return Some("ジョブの外".into());
        }
        // ハンドルに None を渡すと、自分が入っているジョブの情報が返る
        let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let lim = unsafe {
            QueryInformationJobObject(
                None,
                JobObjectExtendedLimitInformation,
                &mut ext as *mut _ as *mut _,
                std::mem::size_of_val(&ext) as u32,
                None,
            )
        };
        let mut acc = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let accr = unsafe {
            QueryInformationJobObject(
                None,
                JobObjectBasicAccountingInformation,
                &mut acc as *mut _ as *mut _,
                std::mem::size_of_val(&acc) as u32,
                None,
            )
        };
        let flags = match lim {
            Ok(()) => {
                let f = ext.BasicLimitInformation.LimitFlags;
                format!(
                    "LimitFlags=0x{:x} KILL_ON_JOB_CLOSE={} BREAKAWAY_OK={} SILENT_BREAKAWAY_OK={}",
                    f.0,
                    f.contains(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE),
                    f.contains(JOB_OBJECT_LIMIT_BREAKAWAY_OK),
                    f.contains(JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
                )
            }
            Err(e) => format!("設定を読めない（{e}）"),
        };
        let procs = match accr {
            Ok(()) => format!("ジョブの中のプロセス {} 個", acc.ActiveProcesses),
            Err(_) => "プロセス数は不明".into(),
        };
        Some(format!("ジョブの中: {flags}、{procs}"))
    }
}
