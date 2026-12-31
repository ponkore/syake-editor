//! 接続口。1 プロジェクト = 1 バックエンド（docs/concept-r4.md §4-2、§7-2）。
//!
//! - Unix: `<実行時のフォルダ>/<key>.sock`。フォルダは 0700、ソケットは 0600。二重起動は
//!   `<key>.lock` の flock で防ぐ（落ちたバックエンドのソケットのファイルを、安全に消して作り直すため）。
//!   接続したら、両側で相手の uid を確かめる。
//! - Windows: `\\.\pipe\syake-<user>-<key>`。DACL を本人だけにし、リモートからの接続を拒否する。
//!   二重起動は first_pipe_instance で防ぐ。パイプの名前は全ユーザーで共有されるので、
//!   クライアントはパイプの所有者が本人かを確かめる（他人が先に同じ名前で待ち構えるのを防ぐ）。
//!   パイプの所有者は明示して本人にする（昇格した管理者では、既定の所有者が Administrators になるため）。
//!
//! `key` はプロジェクトと実行時のフォルダから決める。

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use syake_i18n::tr;

use crate::dirs;
use crate::project::Project;

/// ログがこれより大きくなったら、起動の前に `.old` に回す。
const LOG_ROTATE_BYTES: u64 = 1 << 20;

pub struct Endpoint {
    pub project: Project,
    pub key: String,
    /// 付けたオプション（[`dirs::instance`]。ふだんは空）
    pub instance: String,
    runtime: PathBuf,
}

fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl Endpoint {
    /// このプロセスのオプションでの接続口
    pub fn new(project: Project) -> Self {
        Self::with_instance(project, dirs::instance())
    }

    pub fn with_instance(project: Project, instance: String) -> Self {
        let runtime = dirs::runtime_dir();
        let mut id = format!("{}\n{}", project.id(), runtime.display());
        if !instance.is_empty() {
            id.push('\n');
            id.push_str(&instance);
        }
        let key = format!("{:012x}", fnv64(&id) & 0xffff_ffff_ffff);
        Self { project, key, instance, runtime }
    }

    pub fn info_path(&self) -> PathBuf {
        self.runtime.join(format!("{}.info", self.key))
    }

    pub fn log_path(&self) -> PathBuf {
        dirs::log_dir().join(format!("{}.log", self.key))
    }

    /// 表示用の名前（プロジェクトと、付けたオプション）
    pub fn describe(&self) -> String {
        describe(&self.project, &self.instance)
    }

    /// 表示用の接続先
    pub fn address(&self) -> String {
        imp::address(self)
    }
}

/// 実行時のフォルダに置く、動いているバックエンドの情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub pid: u32,
    pub proto: u32,
    pub project: Project,
    pub instance: String,
    pub path: PathBuf,
}

impl Info {
    pub fn endpoint(&self) -> Endpoint {
        Endpoint::with_instance(self.project.clone(), self.instance.clone())
    }
}

fn describe(project: &Project, instance: &str) -> String {
    if instance.is_empty() { project.describe() } else { format!("{}  [{instance}]", project.describe()) }
}

pub fn write_info(ep: &Endpoint, pid: u32, proto: u32) -> io::Result<()> {
    let project = ep.project.root().map(|p| p.display().to_string()).unwrap_or_default();
    std::fs::write(ep.info_path(), format!("pid={pid}\nproto={proto}\nproject={project}\ninstance={}\n", ep.instance))
}

pub fn remove_info(ep: &Endpoint) {
    let _ = std::fs::remove_file(ep.info_path());
}

fn parse_info(text: &str, path: PathBuf) -> Option<Info> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    let project = match get("project")? {
        "" => Project::None,
        p => Project::Root(PathBuf::from(p)),
    };
    // 前の版の情報ファイルには無い
    let instance = get("instance").unwrap_or_default().to_string();
    Some(Info { pid: get("pid")?.parse().ok()?, proto: get("proto")?.parse().ok()?, project, instance, path })
}

/// 実行時のフォルダにある情報ファイルの一覧。
pub fn list_infos() -> Vec<Info> {
    let Ok(rd) = std::fs::read_dir(dirs::runtime_dir()) else { return Vec::new() };
    let mut out: Vec<Info> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("info"))
        .filter_map(|p| parse_info(&std::fs::read_to_string(&p).ok()?, p))
        .collect();
    out.sort_by_key(|i| describe(&i.project, &i.instance));
    out
}

/// syake の中の端末（M-x vterm、M-x shell）で動くプログラムに渡す環境変数。値は `<バックエンドの pid>:<端末の番号>`
pub const INSIDE_ENV: &str = "SYAKE_INSIDE";

/// [`INSIDE_ENV`] の値を作る
pub fn inside_value(pid: u32, token: u64) -> String {
    format!("{pid}:{token}")
}

fn parse_inside(s: &str) -> Option<(u32, u64)> {
    let (pid, token) = s.split_once(':')?;
    Some((pid.parse().ok()?, token.parse().ok()?))
}

/// syake の中の端末で動いていれば、外側のバックエンドと、端末の番号。外側がもう止まっていれば None（端末の中で
/// 起動した tmux などに、環境変数だけが残っていることがある）
pub fn inside() -> Option<(Endpoint, u64)> {
    inside_of(&std::env::var(INSIDE_ENV).ok()?)
}

fn inside_of(value: &str) -> Option<(Endpoint, u64)> {
    let (pid, token) = parse_inside(value)?;
    let info = list_infos().into_iter().find(|i| i.pid == pid && crate::sys::pid_alive(pid))?;
    Some((info.endpoint(), token))
}

pub struct SpawnInfo {
    pub pid: u32,
    /// Windows: ジョブから抜けて起動できたか（Unix は None）
    pub breakaway: Option<bool>,
}

/// バックエンドを、クライアントから切り離して起動する。`exe` は syake の実行ファイル。
/// バックエンドの標準エラー出力はログファイルに書く。
pub fn spawn_backend(ep: &Endpoint, exe: &Path) -> io::Result<SpawnInfo> {
    dirs::ensure_runtime_dir()?;
    dirs::ensure_log_dir()?;
    let log_path = ep.log_path();
    if std::fs::metadata(&log_path).map(|m| m.len() > LOG_ROTATE_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.old"));
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path)?;
    let mut cmd = Command::new(exe);
    cmd.arg("backend");
    match ep.project.root() {
        Some(root) => cmd.arg("--project").arg(root),
        None => cmd.arg("--no-project"),
    };
    // 実行時のフォルダを固定して渡す（クライアントと同じ接続口で待ち受けるように）
    cmd.env("SYAKE_RUNTIME_DIR", &ep.runtime);
    cmd.env("SYAKE_INSTANCE", &ep.instance);
    // バックエンドは、起動した端末とは別に生き続ける
    cmd.env_remove(INSIDE_ENV);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(log));
    imp::spawn_detached(cmd)
}

pub use imp::{Listener, Stream, bind, connect};

// ---------------------------------------------------------------------------- Unix
#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::AsRawFd;
    use std::os::unix::process::CommandExt;
    use tokio::net::{UnixListener, UnixStream};

    pub type Stream = UnixStream;

    fn sock_path(ep: &Endpoint) -> PathBuf {
        ep.runtime.join(format!("{}.sock", ep.key))
    }

    pub fn address(ep: &Endpoint) -> String {
        sock_path(ep).display().to_string()
    }

    fn my_uid() -> u32 {
        unsafe { libc::getuid() }
    }

    pub struct Listener {
        inner: UnixListener,
        path: PathBuf,
        _lock: std::fs::File,
    }

    /// None なら、ほかのバックエンドが動いている（または起動中）
    pub fn bind(ep: &Endpoint) -> io::Result<Option<Listener>> {
        let dir = dirs::ensure_runtime_dir()?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{}.lock", ep.key)))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
        let path = sock_path(ep);
        let _ = std::fs::remove_file(&path); // ロックを持っているので、残っていれば古いもの
        let inner = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Some(Listener { inner, path, _lock: lock }))
    }

    impl Listener {
        pub async fn accept(&mut self) -> io::Result<Stream> {
            loop {
                let (s, _) = self.inner.accept().await?;
                // 本人以外は切る（フォルダの権限に加えて二重に確かめる）
                match s.peer_cred() {
                    Ok(c) if c.uid() == my_uid() => return Ok(s),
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
        if s.peer_cred()?.uid() != my_uid() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, tr!("The backend belongs to another user")));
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
                // 標準入出力より後の fd をすべて閉じる。親（クライアント）の fd を引き継ぐと、
                // クライアントの出力を読んでいる呼び出し元（$EDITOR として呼ばれる場合など）が、
                // バックエンドが終わるまで出力の終わりを待ち続けてしまう（§4-2）。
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

    /// macOS: 開いている fd を一覧して閉じる（上限まで 1 つずつ閉じると、上限が大きいときに時間がかかる）
    #[cfg(target_os = "macos")]
    fn close_inherited_fds(buf: &mut [libc::proc_fdinfo]) {
        let size = std::mem::size_of_val(buf) as i32;
        let n =
            unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDLISTFDS, 0, buf.as_mut_ptr() as *mut _, size) };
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

    fn pipe_name(ep: &Endpoint) -> String {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        format!(r"\\.\pipe\syake-{}-{}", user.to_lowercase(), ep.key)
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
            // 所有者も本人にする。指定しないと、昇格した管理者（GitHub Actions など）では
            // 所有者が Administrators グループになり、クライアントの確認（owner_is_me）で弾かれる
            let sid = user_sid()?;
            let sddl = format!("O:{sid}D:P(A;;GA;;;{sid})");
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

    /// None なら、ほかのバックエンドが動いている（または起動中）
    pub fn bind(ep: &Endpoint) -> io::Result<Option<Listener>> {
        dirs::ensure_runtime_dir()?;
        let name = pipe_name(ep);
        let mut sa = SecAttrs::owner_only()?;
        let next = match sa.create(&name, true) {
            Ok(p) => p,
            // ERROR_ACCESS_DENIED: 同じ名前のパイプがある（ほかのバックエンド）
            Err(e) if e.raw_os_error() == Some(5) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(Some(Listener { name, sa, next }))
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
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, tr!("The pipe is owned by another user")));
        }
        Ok(c)
    }

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    pub fn spawn_detached(mut cmd: Command) -> io::Result<SpawnInfo> {
        // 自分の標準入出力のハンドルを継承させない。CreateProcess はハンドルの継承を有効にして
        // 呼ばれるため、継承可能なハンドルはすべてバックエンドに渡る。クライアントの出力を
        // 読んでいる呼び出し元が、出力の終わりを待ち続けてしまう（§4-2）。
        unsafe {
            use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
            use windows::Win32::System::Console::{
                GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            };
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                if let Ok(h) = GetStdHandle(h)
                    && !h.is_invalid()
                {
                    let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
                }
            }
        }
        // 端末がジョブオブジェクトで子プロセスをまとめて終わらせる場合に備え、ジョブから抜けて起動する。
        // ジョブが許していなければ抜けずに起動する（WezTerm のジョブには KILL_ON_JOB_CLOSE が無かった）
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 画面を開く syake を起動して確かめると、端末のあるところ（Windows ではいつも）で画面が開いて止まるので、
    /// 判定だけを確かめる
    #[test]
    fn 外側がもう無ければ_中とは見なさない() {
        assert_eq!(parse_inside(&inside_value(12, 3)), Some((12, 3)));
        assert!(inside_of("0:1").is_none());
        assert!(inside_of("x").is_none());
    }

    #[test]
    fn 情報ファイルの読み取り() {
        let i = parse_info("pid=12\nproto=1\nproject=/a/b\n", "x.info".into()).unwrap();
        assert_eq!((i.pid, i.proto, i.project), (12, 1, Project::Root("/a/b".into())));
        let i = parse_info("pid=3\nproto=1\nproject=\n", "y.info".into()).unwrap();
        assert_eq!(i.project, Project::None);
        assert!(parse_info("pid=3\n", "z.info".into()).is_none());
    }

    #[test]
    fn 接続口の名前はプロジェクトごとに違う() {
        let a = Endpoint::new(Project::Root("/a".into()));
        let b = Endpoint::new(Project::Root("/b".into()));
        let n = Endpoint::new(Project::None);
        assert_eq!(a.key.len(), 12);
        assert_ne!(a.key, b.key);
        assert_ne!(a.key, n.key);
        assert_eq!(a.key, Endpoint::new(Project::Root("/a".into())).key);
    }
}
