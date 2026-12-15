//! 接続口。1 プロジェクト = 1 バックエンド。
//!
//! - Unix: `<実行時のフォルダ>/<ns>-<key>.sock`。フォルダは 0700。二重起動は
//!   `<ns>-<key>.lock` の flock で防ぐ（古いソケットのファイルを安全に消すため）。
//!   接続したら相手の uid を確かめる。
//! - Windows: `\\.\pipe\syake-spike-<user>-<ns>-<key>`。DACL を本人だけにする。
//!   二重起動は first_pipe_instance で防ぐ。接続したらパイプの所有者が本人かを確かめる
//!   （他人が先に同じ名前のパイプを作って待ち構える攻撃を防ぐ）。
//!
//! `ns` は試験用の名前空間（環境変数 SYAKE_SPIKE_NS）。

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Endpoint {
    pub project: PathBuf,
    pub key: String,
    pub ns: String,
}

pub fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// cwd から上にたどって `.git` のあるフォルダ。無ければ cwd。
pub fn project_root(start: &Path) -> PathBuf {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut p = start.as_path();
    loop {
        if p.join(".git").exists() {
            return p.to_path_buf();
        }
        match p.parent() {
            Some(q) => p = q,
            None => return start,
        }
    }
}

impl Endpoint {
    pub fn for_project(dir: &Path) -> Self {
        let project = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let mut s = project.display().to_string();
        if cfg!(windows) {
            s = s.to_lowercase();
        }
        let ns = std::env::var("SYAKE_SPIKE_NS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "default".into());
        Self { project, key: format!("{:012x}", fnv64(&s) & 0xffff_ffff_ffff), ns }
    }

    pub fn base(&self) -> String {
        format!("{}-{}", self.ns, self.key)
    }

    pub fn info_path(&self) -> PathBuf {
        runtime_dir().join(format!("{}.info", self.base()))
    }

    pub fn log_path(&self) -> PathBuf {
        runtime_dir().join(format!("{}.log", self.base()))
    }

    /// 表示用の接続先
    pub fn address(&self) -> String {
        imp::address(self)
    }
}

pub fn runtime_dir() -> PathBuf {
    imp::runtime_dir()
}

pub fn ensure_runtime_dir() -> io::Result<PathBuf> {
    imp::ensure_runtime_dir()
}

pub fn write_info(ep: &Endpoint, pid: u32, proto: u32) -> io::Result<()> {
    std::fs::write(ep.info_path(), format!("pid={pid}\nproto={proto}\nns={}\nproject={}\n", ep.ns, ep.project.display()))
}

/// 実行時のフォルダにある、指定の ns のバックエンドの情報 (pid, project)
pub fn list_infos(ns: &str) -> Vec<(u32, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(runtime_dir()) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("info") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}=")).map(|s| s.to_string()));
        if get("ns").as_deref() != Some(ns) {
            continue;
        }
        let pid = get("pid").and_then(|s| s.parse().ok()).unwrap_or(0);
        out.push((pid, get("project").unwrap_or_default(), p));
    }
    out
}

pub struct SpawnInfo {
    pub pid: u32,
    /// Windows: ジョブから抜けて起動できたか（None は Unix）
    pub breakaway: Option<bool>,
}

/// バックエンドを、クライアントから切り離して起動する。
pub fn spawn_backend(ep: &Endpoint, extra_env: &[(&str, &str)]) -> io::Result<SpawnInfo> {
    ensure_runtime_dir()?;
    let exe = std::env::current_exe()?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(ep.log_path())?;
    let mut cmd = Command::new(exe);
    cmd.arg("backend").arg("--project").arg(&ep.project);
    cmd.env("SYAKE_SPIKE_NS", &ep.ns);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(log));
    imp::spawn_detached(cmd)
}

pub use imp::{Stream, bind, connect};

// ---------------------------------------------------------------------------- Unix
#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::process::CommandExt;
    use tokio::net::{UnixListener, UnixStream};

    pub type Stream = UnixStream;

    pub fn runtime_dir() -> PathBuf {
        let uid = unsafe { libc::getuid() };
        match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d).join("syake-spike"),
            _ => std::env::temp_dir().join(format!("syake-spike-{uid}")),
        }
    }

    pub fn ensure_runtime_dir() -> io::Result<PathBuf> {
        let d = runtime_dir();
        if !d.exists() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d)?;
        }
        let m = std::fs::metadata(&d)?;
        let uid = unsafe { libc::getuid() };
        if m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} の所有者か権限が不正（uid={} mode={:o}）", d.display(), m.uid(), m.mode() & 0o777),
            ));
        }
        Ok(d)
    }

    fn sock_path(ep: &Endpoint) -> PathBuf {
        runtime_dir().join(format!("{}.sock", ep.base()))
    }

    pub fn address(ep: &Endpoint) -> String {
        sock_path(ep).display().to_string()
    }

    pub struct Listener {
        inner: UnixListener,
        path: PathBuf,
        _lock: std::fs::File,
    }

    /// None なら、ほかのバックエンドが動いている（または起動中）
    pub fn bind(ep: &Endpoint) -> io::Result<Option<(Listener, String)>> {
        let dir = ensure_runtime_dir()?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{}.lock", ep.base())))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
        let path = sock_path(ep);
        let _ = std::fs::remove_file(&path); // ロックを持っているので、残っていれば古いもの
        let inner = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let dm = std::fs::metadata(&dir)?.mode() & 0o777;
        let sm = std::fs::metadata(&path)?.mode() & 0o777;
        let security = format!("フォルダ {dm:o}、ソケット {sm:o}、相手の uid を確認");
        Ok(Some((Listener { inner, path, _lock: lock }, security)))
    }

    impl Listener {
        pub async fn accept(&mut self) -> io::Result<Stream> {
            loop {
                let (s, _) = self.inner.accept().await?;
                // 本人以外は切る（フォルダの権限に加えて二重に確かめる）
                match s.peer_cred() {
                    Ok(c) if c.uid() == unsafe { libc::getuid() } => return Ok(s),
                    _ => continue,
                }
            }
        }
        pub fn cleanup(&self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn connect(ep: &Endpoint) -> io::Result<Stream> {
        let s = UnixStream::connect(sock_path(ep)).await?;
        let c = s.peer_cred()?;
        if c.uid() != unsafe { libc::getuid() } {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "バックエンドが別のユーザーのもの"));
        }
        Ok(s)
    }

    pub fn spawn_detached(mut cmd: Command) -> io::Result<SpawnInfo> {
        // fork の後はメモリを確保できないので、fd の一覧の置き場を先に用意する
        #[cfg(target_os = "macos")]
        let mut fds: Vec<libc::proc_fdinfo> = vec![unsafe { std::mem::zeroed() }; 4096];
        unsafe {
            cmd.pre_exec(move || {
                libc::setsid();
                // 標準入出力より後の fd をすべて閉じる。親（クライアント）の fd を
                // 引き継ぐと、クライアントの出力を読んでいる呼び出し元が、
                // バックエンドが終わるまで出力の終わりを待ち続けてしまう。
                // （O_CLOEXEC の付け忘れや、別スレッドとの競合で漏れるものも含めて閉じる）
                close_inherited_fds(
                    #[cfg(target_os = "macos")]
                    &mut fds,
                );
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok(SpawnInfo { pid: child.id(), breakaway: None })
    }

    /// macOS: 開いている fd を一覧して閉じる（上限まで 1 つずつ閉じると、
    /// 上限が大きいとき（100 万など）に時間がかかる）
    #[cfg(target_os = "macos")]
    fn close_inherited_fds(buf: &mut [libc::proc_fdinfo]) {
        let size = std::mem::size_of_val(buf) as i32;
        let n = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDLISTFDS, 0, buf.as_mut_ptr() as *mut _, size) };
        if n <= 0 {
            return;
        }
        let count = n as usize / std::mem::size_of::<libc::proc_fdinfo>();
        for fi in &buf[..count] {
            if fi.proc_fd >= 3 {
                unsafe { libc::close(fi.proc_fd) };
            }
        }
    }

    /// Linux: close_range が使えればそれで、無ければ上限まで閉じる
    #[cfg(not(target_os = "macos"))]
    fn close_inherited_fds() {
        #[cfg(target_os = "linux")]
        if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) } == 0 {
            return;
        }
        let max = unsafe { libc::getdtablesize() }.clamp(256, 65536);
        for fd in 3..max {
            unsafe { libc::close(fd) };
        }
    }
}

// ---------------------------------------------------------------------------- Windows
#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::*;
    use windows::Win32::Security::*;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};

    pub type Stream = NamedPipeClient;

    pub fn runtime_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("syake-spike")
    }

    pub fn ensure_runtime_dir() -> io::Result<PathBuf> {
        let d = runtime_dir();
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    fn pipe_name(ep: &Endpoint) -> String {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        format!(r"\\.\pipe\syake-spike-{}-{}", user.to_lowercase(), ep.base())
    }

    pub fn address(ep: &Endpoint) -> String {
        pipe_name(ep)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn pwstr_to_string(p: PWSTR) -> String {
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe {
            let _ = LocalFree(Some(HLOCAL(p.0 as *mut c_void)));
        }
        s
    }

    /// 現在のユーザーの SID（文字列）
    fn user_sid() -> io::Result<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let mut len = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            let mut buf = vec![0u8; len as usize];
            let r = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), len, &mut len);
            let _ = CloseHandle(token);
            r?;
            let tu = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut s = PWSTR::null();
            ConvertSidToStringSidW(tu.User.Sid, &mut s)?;
            Ok(pwstr_to_string(s))
        }
    }

    /// 本人だけに全アクセスを許す DACL
    struct SecAttrs {
        sa: SECURITY_ATTRIBUTES,
    }
    unsafe impl Send for SecAttrs {}

    impl SecAttrs {
        fn owner_only() -> io::Result<Self> {
            let sddl = format!("D:P(A;;GA;;;{})", user_sid()?);
            let w = wide(&sddl);
            let mut sd = PSECURITY_DESCRIPTOR::default();
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), 1, &mut sd, None)?;
            }
            Ok(Self {
                sa: SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd.0,
                    bInheritHandle: false.into(),
                },
            })
        }
        fn create(&mut self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
            unsafe {
                ServerOptions::new()
                    .first_pipe_instance(first)
                    .reject_remote_clients(true)
                    .create_with_security_attributes_raw(name, &mut self.sa as *mut _ as *mut c_void)
            }
        }
    }

    /// パイプに実際に付いている所有者と DACL（SDDL）
    fn describe(handle: HANDLE) -> String {
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
            let e = GetSecurityInfo(handle, SE_KERNEL_OBJECT, info, None, None, None, None, Some(&mut sd));
            if e.0 != 0 {
                return format!("GetSecurityInfo 失敗 {}", e.0);
            }
            let mut s = PWSTR::null();
            let r = ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1, info, &mut s, None);
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            if r.is_err() {
                return "SDDL に変換できない".into();
            }
            pwstr_to_string(s)
        }
    }

    fn owner_is_me(handle: HANDLE) -> io::Result<bool> {
        unsafe {
            let mut owner = PSID::default();
            let mut sd = PSECURITY_DESCRIPTOR::default();
            let e = GetSecurityInfo(
                handle,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut sd),
            );
            if e.0 != 0 {
                return Err(io::Error::from_raw_os_error(e.0 as i32));
            }
            let mut s = PWSTR::null();
            let r = ConvertSidToStringSidW(owner, &mut s);
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            r?;
            Ok(pwstr_to_string(s) == user_sid()?)
        }
    }

    pub struct Listener {
        name: String,
        sa: SecAttrs,
        next: NamedPipeServer,
    }

    pub fn bind(ep: &Endpoint) -> io::Result<Option<(Listener, String)>> {
        ensure_runtime_dir()?;
        let name = pipe_name(ep);
        let mut sa = SecAttrs::owner_only()?;
        let next = match sa.create(&name, true) {
            Ok(p) => p,
            // ERROR_ACCESS_DENIED: 同じ名前のパイプがある（ほかのバックエンド）
            Err(e) if e.raw_os_error() == Some(5) => return Ok(None),
            Err(e) => return Err(e),
        };
        let security = format!("DACL を本人だけに設定: {}", describe(HANDLE(next.as_raw_handle())));
        Ok(Some((Listener { name, sa, next }, security)))
    }

    impl Listener {
        pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
            self.next.connect().await?;
            let fresh = self.sa.create(&self.name, false)?;
            Ok(std::mem::replace(&mut self.next, fresh))
        }
        pub fn cleanup(&self) {}
    }

    pub async fn connect(ep: &Endpoint) -> io::Result<Stream> {
        let name = pipe_name(ep);
        let start = std::time::Instant::now();
        let c = loop {
            match ClientOptions::new().open(&name) {
                Ok(c) => break c,
                // ERROR_PIPE_BUSY: 次のインスタンスができるのを待つ
                Err(e) if e.raw_os_error() == Some(231) && start.elapsed().as_secs() < 2 => {
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await
                }
                Err(e) => return Err(e),
            }
        };
        if !owner_is_me(HANDLE(c.as_raw_handle()))? {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "パイプの所有者が本人ではない"));
        }
        Ok(c)
    }

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    pub fn spawn_detached(mut cmd: Command) -> io::Result<SpawnInfo> {
        // 自分の標準入出力のハンドルを継承させない。CreateProcess はハンドルの継承を
        // 有効にして呼ばれるため、継承可能なハンドルはすべてバックエンドに渡る。
        // クライアントの出力を読んでいる呼び出し元が、出力の終わりを待ち続けてしまう。
        unsafe {
            use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
            use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                if let Ok(h) = GetStdHandle(h) {
                    if !h.is_invalid() {
                        let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
                    }
                }
            }
        }
        // 端末がジョブオブジェクトで子プロセスをまとめて終わらせる場合に備え、
        // ジョブから抜けて起動する。ジョブが許していなければ抜けずに起動する。
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Ok(c) => Ok(SpawnInfo { pid: c.id(), breakaway: Some(true) }),
            Err(e) if e.raw_os_error() == Some(5) => {
                cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                let c = cmd.spawn()?;
                Ok(SpawnInfo { pid: c.id(), breakaway: Some(false) })
            }
            Err(e) => Err(e),
        }
    }
}
