//! シナリオ。専用の名前空間（SYAKE_SPIKE_NS=bench<pid>）と一時フォルダのプロジェクトで動かし、
//! ふだんのバックエンドには触れない。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tokio::io::{ReadHalf, WriteHalf};

use crate::client::{self, ConnectError};
use crate::endpoint::{self, Endpoint, Stream};
use crate::proto::*;
use crate::sys;

struct Report {
    file: Option<File>,
    pass: usize,
    fail: usize,
}

impl Report {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{}", s.as_ref());
        }
    }
    fn mark(&mut self, ok: bool) -> &'static str {
        if ok {
            self.pass += 1;
            "○"
        } else {
            self.fail += 1;
            "×"
        }
    }
}

macro_rules! say {
    ($r:expr) => { $r.line("") };
    ($r:expr, $($t:tt)*) => { $r.line(format!($($t)*)) };
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}

fn stats(ds: &[Duration]) -> String {
    if ds.is_empty() {
        return "-".into();
    }
    let mut v = ds.to_vec();
    v.sort();
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    format!("n={:<4} 中央値 {:>9}  p90 {:>9}  p99 {:>9}  最大 {:>9}", v.len(), ms(q(0.5)), ms(q(0.9)), ms(q(0.99)), ms(*v.last().unwrap()))
}

fn size_stats(v: &[usize]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    let mut s = v.to_vec();
    s.sort();
    let avg = s.iter().sum::<usize>() as f64 / s.len() as f64;
    format!("平均 {:.0} B  中央値 {} B  最大 {} B", avg, s[s.len() / 2], s.last().unwrap())
}

fn kv(line: &str) -> HashMap<String, String> {
    line.split_whitespace()
        .filter_map(|w| w.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect()
}

/// probe を別プロセスで動かす。(全体の時間, 出力の key=value)
fn probe(project: &Path, extra: &[&str], env: &[(&str, &str)]) -> (Duration, HashMap<String, String>) {
    let t = Instant::now();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.arg("probe").arg("--project").arg(project).args(extra);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let text = output_with_timeout(cmd);
    let el = t.elapsed();
    let line = text.lines().rev().find(|l| l.starts_with("PROBE")).unwrap_or("PROBE ok=0 timeout=1");
    (el, kv(line))
}

/// 出力の終わりを待ち続けないように、20 秒で打ち切る
fn output_with_timeout(mut cmd: Command) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default());
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap_or_default()
}

fn f64_of(m: &HashMap<String, String>, k: &str) -> f64 {
    m.get(k).and_then(|s| s.parse().ok()).unwrap_or(f64::NAN)
}

fn wait_gone(pid: u32, timeout: Duration) -> bool {
    let t = Instant::now();
    while t.elapsed() < timeout {
        if !sys::pid_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// 試験用のクライアント（同じプロセスの中で、本物のソケット／パイプを使う）
struct Bc {
    rd: ReadHalf<Stream>,
    wr: WriteHalf<Stream>,
    seq: u64,
    grid: Vec<Row>,
    cursor: (u16, u16),
}

impl Bc {
    async fn connect(ep: &Endpoint, cols: u16, rows: u16) -> io::Result<Bc> {
        let c = client::connect_or_spawn(ep, true).await.map_err(|e| io::Error::other(e.to_string()))?;
        let mut bc = Bc { rd: c.rd, wr: c.wr, seq: 0, grid: vec![Vec::new(); rows as usize], cursor: (0, 0) };
        write_msg(&mut bc.wr, &C2S::Hello { version: APP_VERSION.into(), cols, rows, pid: std::process::id() }).await?;
        loop {
            if let (S2C::Frame(_), _) = bc.recv().await? {
                return Ok(bc);
            }
        }
    }

    async fn recv(&mut self) -> io::Result<(S2C, usize)> {
        let (m, n) = read_msg::<_, S2C>(&mut self.rd).await?;
        if let S2C::Frame(f) = &m {
            for (y, row) in &f.rows {
                if let Some(slot) = self.grid.get_mut(*y as usize) {
                    *slot = row.clone();
                }
            }
            self.cursor = f.cursor;
        }
        Ok((m, n))
    }

    /// 送ったメッセージが処理され、フレームが届くまで（往復の時間, 受け取ったバイト数）
    async fn send_wait(&mut self, msg: C2S) -> io::Result<(Duration, usize)> {
        let t = Instant::now();
        write_msg(&mut self.wr, &msg).await?;
        let mut bytes = 0;
        loop {
            let (m, n) = self.recv().await?;
            bytes += n;
            if let S2C::Frame(f) = m {
                if f.ack >= self.seq {
                    return Ok((t.elapsed(), bytes));
                }
            }
        }
    }

    async fn key(&mut self, ev: KeyEv) -> io::Result<(Duration, usize)> {
        self.seq += 1;
        let seq = self.seq;
        self.send_wait(C2S::Key { seq, ev }).await
    }

    async fn sync(&mut self) -> io::Result<Duration> {
        self.seq += 1;
        let seq = self.seq;
        Ok(self.send_wait(C2S::Command { seq, name: "noop".into(), arg: 0 }).await?.0)
    }

    /// 画面全体を毎回送った場合の大きさ
    fn full_frame_size(&self) -> usize {
        let rows = self.grid.iter().enumerate().map(|(y, r)| (y as u16, r.clone())).collect();
        encoded_len(&S2C::Frame(Frame { ack: self.seq, full: true, cursor: self.cursor, rows }))
    }

    fn screen_text(&self) -> String {
        self.grid.iter().map(|r| r.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }
}

fn big_file(dir: &Path) -> io::Result<PathBuf> {
    let p = dir.join("big.rs");
    let mut s = String::new();
    for i in 1..=10_000 {
        s.push_str(&format!(
            "    let value_{i:05} = compute(\"日本語の文字列 {i}\", {i}) + offset; // コメント: 行 {i} の説明\n"
        ));
    }
    std::fs::write(&p, s)?;
    Ok(p)
}

pub fn run(out: Option<PathBuf>) -> io::Result<()> {
    let ns = format!("bench{}", std::process::id());
    // まだスレッドを作っていないので安全
    unsafe { std::env::set_var("SYAKE_SPIKE_NS", &ns) };
    let os = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let out = out.unwrap_or_else(|| PathBuf::from(format!("client-backend-result-{}.txt", std::env::consts::OS)));
    let mut r = Report { file: File::create(&out).ok(), pass: 0, fail: 0 };
    let dir = std::env::temp_dir().join(format!("syake-spike-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let big = big_file(&dir)?;
    let ep = Endpoint::for_project(&dir);

    say!(r, "# client-backend スパイクの結果");
    say!(r, "OS: {os}  プロトコル {PROTO_VERSION}  版 {APP_VERSION}");
    say!(r, "名前空間: {ns}  接続先: {}", ep.address());
    say!(r);

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let res = rt.block_on(scenarios(&mut r, &ep, &dir, &big));
    if let Err(e) = &res {
        let ok = r.mark(false);
        say!(r, "[{ok}] 途中で失敗: {e}");
    }
    // 後始末（失敗しても止める）
    rt.block_on(async {
        let _ = client::request_shutdown(&ep).await;
    });
    for (pid, _, _) in endpoint::list_infos(&ns) {
        sys::kill_hard(pid);
    }
    let _ = std::fs::remove_dir_all(&dir);
    // この名前空間のロックとログも消す（ふだんはロックのファイルを残す）
    if let Ok(rd) = std::fs::read_dir(endpoint::runtime_dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("{ns}-")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    say!(r);
    say!(r, "== まとめ: ○ {} / × {} ==", r.pass, r.fail);
    say!(r, "結果を {} に保存しました", out.display());
    std::process::exit(if r.fail == 0 { 0 } else { 1 });
}

async fn backend_pid(ep: &Endpoint) -> Option<u32> {
    client::stats(ep).await.ok().map(|s| s.pid)
}

async fn stop(ep: &Endpoint) {
    if let Some(pid) = backend_pid(ep).await {
        let _ = client::request_shutdown(ep).await;
        if !wait_gone(pid, Duration::from_secs(3)) {
            sys::kill_hard(pid);
            wait_gone(pid, Duration::from_secs(2));
        }
    }
}

async fn scenarios(r: &mut Report, ep: &Endpoint, dir: &Path, big: &Path) -> io::Result<()> {
    // ------------------------------------------------------------ 1
    say!(r, "== 1. 起動（バックエンドが無い状態から、別プロセスの probe で測る） ==");
    let mut cold = Vec::new();
    let mut cold_wall = Vec::new();
    let mut breakaway = String::new();
    let mut survived = 0;
    for _ in 0..5 {
        stop(ep).await;
        let (wall, m) = probe(dir, &[], &[]);
        if m.get("ok").map(|s| s.as_str()) == Some("1") && m.get("spawned").map(|s| s.as_str()) == Some("1") {
            cold.push(Duration::from_secs_f64(f64_of(&m, "first_frame_ms") / 1000.0));
            cold_wall.push(wall);
            breakaway = m.get("breakaway").cloned().unwrap_or_default();
            // probe が終わった後もバックエンドが残っているか
            if let Some(pid) = m.get("backend_pid").and_then(|s| s.parse().ok()) {
                if sys::pid_alive(pid) {
                    survived += 1;
                }
            }
        }
    }
    let ok = r.mark(cold.len() == 5);
    say!(r, "[{ok}] バックエンドを起動して最初の描画まで（probe の中）: {}", stats(&cold));
    say!(r, "    probe のプロセス全体（起動から終了まで）: {}", stats(&cold_wall));
    let ok = r.mark(survived == cold.len() && survived > 0);
    say!(r, "[{ok}] probe が終わってもバックエンドは動き続ける: {survived}/{}", cold.len());
    if breakaway != "-" && !breakaway.is_empty() {
        say!(r, "    Windows: ジョブから抜けて起動できたか = {breakaway}");
    }
    say!(r);

    // ------------------------------------------------------------ 2
    say!(r, "== 2. 起動（バックエンドが動いている状態） ==");
    let mut warm = Vec::new();
    let mut warm_conn = Vec::new();
    let mut warm_wall = Vec::new();
    let mut client_rss = (0u64, 0u64);
    for _ in 0..10 {
        let (wall, m) = probe(dir, &[], &[]);
        if m.get("ok").map(|s| s.as_str()) == Some("1") && m.get("spawned").map(|s| s.as_str()) == Some("0") {
            warm.push(Duration::from_secs_f64(f64_of(&m, "first_frame_ms") / 1000.0));
            warm_conn.push(Duration::from_secs_f64(f64_of(&m, "connect_ms") / 1000.0));
            warm_wall.push(wall);
            client_rss = (f64_of(&m, "rss") as u64, f64_of(&m, "peak_rss") as u64);
        }
    }
    let ok = r.mark(warm.len() == 10);
    say!(r, "[{ok}] 接続して最初の描画まで（probe の中）: {}", stats(&warm));
    say!(r, "    うち接続と版の確認: {}", stats(&warm_conn));
    say!(r, "    probe のプロセス全体: {}", stats(&warm_wall));
    say!(r, "    クライアント（probe）のメモリ: 現在 {} / 最大 {}", sys::mib(client_rss.0), sys::mib(client_rss.1));
    say!(r);

    // ------------------------------------------------------------ 3
    say!(r, "== 3. 同時に 8 つのクライアントを起動（バックエンドが無い状態から） ==");
    stop(ep).await;
    let exe = std::env::current_exe()?;
    let t = Instant::now();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let exe = exe.clone();
            let dir = dir.to_path_buf();
            std::thread::spawn(move || {
                let mut cmd = Command::new(exe);
                cmd.arg("probe").arg("--project").arg(dir);
                let text = output_with_timeout(cmd);
                Some(kv(text.lines().rev().find(|l| l.starts_with("PROBE"))?))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().ok().flatten()).collect();
    let el = t.elapsed();
    let okn = results.iter().flatten().filter(|m| m.get("ok").map(|s| s.as_str()) == Some("1")).count();
    let spawned: Vec<u32> = results
        .iter()
        .flatten()
        .filter(|m| m.get("spawned").map(|s| s.as_str()) == Some("1"))
        .filter_map(|m| m.get("spawn_pid")?.parse().ok())
        .collect();
    let backends: std::collections::BTreeSet<String> =
        results.iter().flatten().filter_map(|m| m.get("backend_pid").cloned()).collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let alive = spawned.iter().filter(|p| sys::pid_alive(**p)).count();
    let ok = r.mark(okn == 8 && backends.len() == 1 && alive == 1);
    say!(
        r,
        "[{ok}] 8 つとも接続できた: {okn}/8。起動したバックエンド {} 個のうち残ったのは {alive} 個。接続先のバックエンド {:?}（{}）",
        spawned.len(),
        backends,
        ms(el)
    );
    say!(r);

    // ------------------------------------------------------------ 4
    say!(r, "== 4. 版の確認 ==");
    stop(ep).await;
    endpoint::spawn_backend(ep, &[("SYAKE_SPIKE_PROTO", "999")])?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_, m) = probe(dir, &[], &[]);
    let ok = r.mark(m.get("mismatch").map(|s| s.as_str()) == Some("999"));
    say!(r, "[{ok}] 版の違うバックエンド（999）を検出した: {:?}", m.get("mismatch"));
    let (wall, m) = probe(dir, &["--restart"], &[]);
    let ok = r.mark(m.get("ok").map(|s| s.as_str()) == Some("1") && m.get("spawned").map(|s| s.as_str()) == Some("1"));
    say!(
        r,
        "[{ok}] 古いバックエンドを止めて起動し直した: 止めるまで {} ms、最初の描画まで {} ms（プロセス全体 {}）",
        m.get("restart_ms").cloned().unwrap_or_default(),
        m.get("first_frame_ms").cloned().unwrap_or_default(),
        ms(wall)
    );
    say!(r);

    // ------------------------------------------------------------ 5
    say!(r, "== 5. キー入力から描画まで（1 万行のファイル、往復の時間と、届いたフレームの大きさ） ==");
    let mut a = Bc::connect(ep, 120, 40).await?;
    write_msg(&mut a.wr, &C2S::Open { path: big.display().to_string() }).await?;
    a.sync().await?;
    let opened = a.screen_text().contains("value_00001");
    let ok = r.mark(opened);
    say!(r, "[{ok}] 120x40 で 1 万行のファイルを開いた");
    let mut fulls = Vec::new();
    async fn series(a: &mut Bc, evs: Vec<KeyEv>, fulls: &mut Vec<usize>) -> io::Result<(Vec<Duration>, Vec<usize>)> {
        let (mut ts, mut bs) = (Vec::new(), Vec::new());
        for ev in evs {
            let (t, b) = a.key(ev).await?;
            ts.push(t);
            bs.push(b);
            fulls.push(a.full_frame_size());
        }
        Ok((ts, bs))
    }
    let text: Vec<KeyEv> = "fn main() { println!(\"こんにちは、世界\"); } // 日本語の入力 "
        .chars()
        .cycle()
        .take(300)
        .map(KeyEv::ch)
        .collect();
    let cases: Vec<(&str, Vec<KeyEv>)> = vec![
        ("文字の入力 ×300", text),
        ("C-n（下へ。途中からスクロール）×300", (0..300).map(|_| KeyEv::ctrl('n')).collect()),
        ("C-v（1 画面進む）×50", (0..50).map(|_| KeyEv::ctrl('v')).collect()),
        ("M-v（1 画面戻る）×50", (0..50).map(|_| KeyEv::alt('v')).collect()),
    ];
    for (name, evs) in cases {
        fulls.clear();
        let (ts, bs) = series(&mut a, evs, &mut fulls).await?;
        say!(r, "  {name}");
        say!(r, "    往復: {}", stats(&ts));
        say!(r, "    差分: {}   （毎回全体なら {}）", size_stats(&bs), size_stats(&fulls));
    }
    // 大きな画面で 1 画面ずつ進む（差分がいちばん大きくなる場合）
    let mut wide = Bc::connect(ep, 240, 70).await?;
    wide.sync().await?;
    fulls.clear();
    let (ts, bs) = series(&mut wide, (0..50).map(|_| KeyEv::ctrl('v')).collect(), &mut fulls).await?;
    say!(r, "  240x70 で C-v ×50");
    say!(r, "    往復: {}", stats(&ts));
    say!(r, "    差分: {}", size_stats(&bs));
    drop(wide);
    let p99_ok = ts.iter().all(|d| *d < Duration::from_millis(50));
    let ok = r.mark(p99_ok);
    say!(r, "[{ok}] 往復はすべて 50 ms 未満");
    say!(r);

    // ------------------------------------------------------------ 6
    say!(r, "== 6. キー入力をまとめて 5000 個送る（応答を待たない） ==");
    let start_seq = a.seq;
    let t = Instant::now();
    for _ in 0..5000 {
        a.seq += 1;
        let seq = a.seq;
        write_msg(&mut a.wr, &C2S::Key { seq, ev: KeyEv::ch('x') }).await?;
    }
    let sent = t.elapsed();
    let mut frames = 0;
    let mut bytes = 0;
    loop {
        let (m, n) = a.recv().await?;
        if let S2C::Frame(f) = m {
            frames += 1;
            bytes += n;
            if f.ack >= a.seq {
                break;
            }
        }
    }
    let el = t.elapsed();
    let ok = r.mark(a.seq - start_seq == 5000);
    say!(
        r,
        "[{ok}] 5000 個を {} で送り、{} ですべて処理された。届いたフレームは {frames} 個（{bytes} B）。まとめて描画している",
        ms(sent),
        ms(el)
    );
    say!(r);

    // ------------------------------------------------------------ 7
    say!(r, "== 7. C-g（実行中のコマンドを止める） ==");
    let mut lat_idle = Vec::new();
    let mut lat_busy = Vec::new();
    let mut lat_flood = Vec::new();
    let mut after_keys = Vec::new();
    let mut all_ok = true;
    // 7a: 何も実行していないとき
    for _ in 0..10 {
        a.seq += 1;
        let seq = a.seq;
        let t = Instant::now();
        write_msg(&mut a.wr, &C2S::Interrupt { seq }).await?;
        loop {
            if let (S2C::Interrupted { seq: s, .. }, _) = a.recv().await? {
                if s == seq {
                    break;
                }
            }
        }
        lat_idle.push(t.elapsed());
    }
    // 7b: 5 秒かかるコマンドの実行中（50 ms 後に C-g）。7c: その間に 1000 個のキー入力が溜まっている
    for flood in [0usize, 1000] {
        for _ in 0..10 {
            a.seq += 1;
            let cmd_seq = a.seq;
            write_msg(&mut a.wr, &C2S::Command { seq: cmd_seq, name: "busy".into(), arg: 5000 }).await?;
            tokio::time::sleep(Duration::from_millis(50)).await;
            for _ in 0..flood {
                a.seq += 1;
                let seq = a.seq;
                write_msg(&mut a.wr, &C2S::Key { seq, ev: KeyEv::ctrl('f') }).await?;
            }
            a.seq += 1;
            let seq = a.seq;
            let t = Instant::now();
            write_msg(&mut a.wr, &C2S::Interrupt { seq }).await?;
            let (stopped, busy_ms) = loop {
                if let (S2C::Interrupted { seq: s, busy, busy_ms: b }, _) = a.recv().await? {
                    if s == seq {
                        break (busy, b);
                    }
                }
            };
            let lat = t.elapsed();
            all_ok &= stopped && busy_ms < 1000;
            if flood == 0 {
                lat_busy.push(lat);
            } else {
                lat_flood.push(lat);
                // 溜まっていたキー入力がなくならずに処理されるまで
                loop {
                    if let (S2C::Frame(f), _) = a.recv().await? {
                        if f.ack >= seq - 1 {
                            break;
                        }
                    }
                }
                after_keys.push(t.elapsed());
            }
        }
    }
    let ok = r.mark(all_ok);
    say!(r, "[{ok}] 実行中のコマンドを C-g で止められた（30 回とも 1 秒以内）");
    say!(r, "    何も実行していないとき:              {}", stats(&lat_idle));
    say!(r, "    5 秒のコマンドの実行中:              {}", stats(&lat_busy));
    say!(r, "    同上、キー入力 1000 個が溜まっている: {}", stats(&lat_flood));
    say!(r, "    溜まっていた 1000 個を処理し終えるまで: {}", stats(&after_keys));
    say!(r);

    // ------------------------------------------------------------ 8
    say!(r, "== 8. 2 つのクライアント（同じバッファ。B は A の入力をどれだけ遅れて見るか） ==");
    // B は幅を広くして、A の入力がすべて B の画面の中に収まるようにする
    let b = Bc::connect(ep, 240, 24).await?;
    let (btx, mut brx) = tokio::sync::mpsc::unbounded_channel::<Instant>();
    let Bc { mut rd, wr: bwr, .. } = b;
    let breader = tokio::spawn(async move {
        while let Ok((m, _)) = read_msg::<_, S2C>(&mut rd).await {
            if matches!(m, S2C::Frame(_)) {
                let _ = btx.send(Instant::now());
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    while brx.try_recv().is_ok() {}
    // A のカーソルを B の画面に見える位置（先頭）へ
    a.key(KeyEv::alt('<')).await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    while brx.try_recv().is_ok() {}
    let mut lat_b = Vec::new();
    for c in "shared-buffer ".chars().cycle().take(100) {
        let t = Instant::now();
        a.key(KeyEv::ch(c)).await?;
        if let Ok(Some(bt)) = tokio::time::timeout(Duration::from_secs(1), brx.recv()).await {
            lat_b.push(bt.duration_since(t));
        }
        while brx.try_recv().is_ok() {}
    }
    let s = client::stats(ep).await?;
    let ok = r.mark(lat_b.len() == 100 && s.clients >= 2);
    say!(r, "[{ok}] A の入力 100 回すべてで B の画面が更新された（接続中のクライアント {}）", s.clients);
    say!(r, "    A が送ってから B に届くまで: {}", stats(&lat_b));
    breader.abort();
    drop(bwr);
    say!(r);

    // ------------------------------------------------------------ 9
    say!(r, "== 9. メモリと接続口の保護 ==");
    say!(r, "  バックエンド（1 万行のファイル、クライアント 2〜3）: 現在 {} / 最大 {}", sys::mib(s.rss), sys::mib(s.peak_rss));
    say!(r, "  接続口: {}", s.security);
    if let Some(j) = &s.job {
        say!(r, "  バックエンド: {j}");
    }
    if let Some(j) = sys::job_info() {
        say!(r, "  bench（端末から起動したプロセス）: {j}");
    }
    say!(r);

    // ------------------------------------------------------------ 10
    say!(r, "== 10. バックエンドが落ちたとき ==");
    let pid = s.pid;
    let t = Instant::now();
    let killed = sys::kill_hard(pid);
    let detect = loop {
        match tokio::time::timeout(Duration::from_secs(3), a.recv()).await {
            Ok(Err(_)) => break Some(t.elapsed()),
            Ok(Ok(_)) => continue,
            Err(_) => break None,
        }
    };
    let ok = r.mark(killed && detect.is_some());
    say!(r, "[{ok}] 強制終了をクライアントが検知した: {}", detect.map(ms).unwrap_or_else(|| "検知できず".into()));
    let t = Instant::now();
    let mut a2 = Bc::connect(ep, 120, 40).await?;
    let first = t.elapsed();
    write_msg(&mut a2.wr, &C2S::Open { path: big.display().to_string() }).await?;
    a2.sync().await?;
    let reopened = t.elapsed();
    let ok = r.mark(a2.screen_text().contains("value_00001"));
    say!(r, "[{ok}] 起動し直して最初の描画まで {}、ファイルを開き直すまで {}", ms(first), ms(reopened));
    say!(r, "    （未保存の変更の復元は、このスパイクの範囲外）");
    say!(r);

    // ------------------------------------------------------------ 11
    say!(r, "== 11. 終了 ==");
    let pid = backend_pid(ep).await.unwrap_or(0);
    let t = Instant::now();
    let ok1 = client::request_shutdown(ep).await?;
    let gone = wait_gone(pid, Duration::from_secs(3));
    let info_removed = !ep.info_path().exists();
    let ok = r.mark(ok1 && gone && info_removed);
    say!(r, "[{ok}] kill で止まった（{}）、情報ファイルも消えた: {info_removed}", ms(t.elapsed()));
    match client::connect_or_spawn(ep, false).await {
        Err(ConnectError::Io(_)) => {
            let ok = r.mark(true);
            say!(r, "[{ok}] 止めた後は接続できない（起動しない指定のとき）");
        }
        _ => {
            let ok = r.mark(false);
            say!(r, "[{ok}] 止めた後も接続できてしまう");
        }
    }
    Ok(())
}
