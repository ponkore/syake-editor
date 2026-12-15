//! OS ごとの小さな処理。

/// プロセスが生きているか。
pub fn pid_alive(pid: u32) -> bool {
    imp::pid_alive(pid)
}

/// このプロセスの現在のメモリ（Unix は RSS、Windows はワーキングセット。バイト）。取れなければ 0。
pub fn rss() -> u64 {
    imp::rss()
}

pub fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0))
}

#[cfg(unix)]
mod imp {
    pub fn pid_alive(pid: u32) -> bool {
        // 自分の子なら回収する（終わった子はゾンビとして残り、kill(0) が成功してしまう）
        unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) };
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    #[cfg(target_os = "macos")]
    pub fn rss() -> u64 {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        let n = unsafe {
            libc::proc_pidinfo(
                std::process::id() as i32,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut _ as *mut _,
                size,
            )
        };
        if n == size { info.pti_resident_size } else { 0 }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn rss() -> u64 {
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
            .map(|pages| pages * page)
            .unwrap_or(0)
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::*;

    pub fn pid_alive(pid: u32) -> bool {
        let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(h, &mut code) }.is_ok();
        unsafe {
            let _ = CloseHandle(h);
        }
        ok && code == 259 // STILL_ACTIVE
    }

    pub fn rss() -> u64 {
        let mut c = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe {
            GetProcessMemoryInfo(GetCurrentProcess(), &mut c, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
        };
        if ok.is_ok() { c.WorkingSetSize as u64 } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn 自分は生きている() {
        assert!(super::pid_alive(std::process::id()));
        assert!(super::rss() > 0);
    }
}
