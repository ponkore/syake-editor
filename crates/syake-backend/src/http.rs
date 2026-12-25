//! 拡張の HTTP（Steel の `http-request`）。1 つの要求を裏のスレッドで動かし、終わったら結果を溜めて編集スレッドを
//! 起こす（[`crate::shell::ShellJobs`] と同じ形）。
//!
//! - HTTP クライアントは ureq。TLS は rustls（暗号は ring）で、サーバーの証明書は OS の信頼ストアで確かめる
//!   （rustls-platform-verifier。社内の証明書を OS に入れている環境でも通る）
//! - プロキシは環境変数（`HTTPS_PROXY` など）に従う（ureq の既定）。ただし、この機械の中（localhost、127.0.0.1 など）
//!   へは、いつも直につなぐ（手元のサーバーへ送るものが、プロキシに出ていかないように）
//! - 4xx / 5xx もエラーにせず、状態の番号と本文を返す（サーバーが返した理由を拡張が見せられるように）
//! - 本文は 16 MiB まで。要求と応答の中身（認証の値を含む）はログに残さない
//! - 止める（`http-cancel!`）と、結果を捨てる（裏のスレッドは、時間切れか応答まで動き続ける）

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use syake_i18n::tr;

/// 起こしてもらう
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// 応答の本文の上限
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// 要求
#[derive(Clone, Debug)]
pub struct HttpReq {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

/// 結果。`Ok` は応答が届いた（状態の番号が 4xx / 5xx でも）。`Err` は届かなかった（理由）
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpResult {
    Ok { status: u16, body: Vec<u8> },
    Err(String),
}

#[derive(Default)]
pub struct HttpJobs {
    wake: Option<Wake>,
    done: Arc<Mutex<Vec<(u64, HttpResult)>>>,
    /// 動いている要求（止めたものは除く）
    running: HashSet<u64>,
    next: u64,
}

impl HttpJobs {
    pub fn set_wake(&mut self, w: Wake) {
        self.wake = Some(w);
    }

    /// 要求を始めて、番号を返す（始められなくても、番号を返して Err を知らせる）
    pub fn start(&mut self, req: HttpReq) -> u64 {
        self.next += 1;
        let job = self.next;
        self.running.insert(job);
        let (done, wake) = (self.done.clone(), self.wake.clone());
        let finish = move |r: HttpResult| {
            done.lock().expect("毒されない").push((job, r));
            if let Some(w) = wake {
                w();
            }
        };
        let f = finish.clone();
        if let Err(e) = std::thread::Builder::new().name(format!("http-{job}")).spawn(move || f(run(&req))) {
            finish(HttpResult::Err(tr!("Cannot make a thread: {error}", error = e)));
        }
        job
    }

    /// 止める（結果は捨てる）。動いていれば true
    pub fn cancel(&mut self, job: u64) -> bool {
        self.running.remove(&job)
    }

    pub fn is_running(&self, job: u64) -> bool {
        self.running.contains(&job)
    }

    /// 終わった要求（止めたものは除く）
    pub fn take(&mut self) -> Vec<(u64, HttpResult)> {
        let all = std::mem::take(&mut *self.done.lock().expect("毒されない"));
        all.into_iter().filter(|(job, _)| self.running.remove(job)).collect()
    }

    /// すべて止める
    pub fn cancel_all(&mut self) {
        self.running.clear();
    }
}

/// 使い回す Agent（接続を使い回す。TLS の設定を作るのは 1 度だけ）
// rustls 0.23.48 で ring の暗号が「耐量子の鍵交換が無い」として非推奨になった。耐量子の鍵交換は aws-lc-rs にしか
// 無いが、aws-lc-rs は Windows のビルドに NASM などが要るので使わない（ふつうの鍵交換で TLS 1.3 / 1.2 はつながる）
#[allow(deprecated)]
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .user_agent(concat!("syake/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn run(req: &HttpReq) -> HttpResult {
    match send(req) {
        Ok((status, body)) => HttpResult::Ok { status, body },
        Err(e) => HttpResult::Err(e),
    }
}

fn send(req: &HttpReq) -> Result<(u16, Vec<u8>), String> {
    let mut b = ureq::http::Request::builder().method(req.method.as_str()).uri(req.url.as_str());
    for (k, v) in &req.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    let body = req.body.clone().unwrap_or_default();
    let r = b.body(body).map_err(|e| tr!("Cannot make the request: {error}", error = e))?;
    let a = agent();
    let local = is_loopback(r.uri().host().unwrap_or_default());
    let mut c = a.configure_request(r).timeout_global(Some(req.timeout));
    if local {
        c = c.proxy(None);
    }
    let r = c.build();
    let mut resp = a.run(r).map_err(describe)?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(describe)?;
    Ok((status, body))
}

/// この機械の中を指すホストの名前か
fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
}

/// 失敗の理由（URL の中の認証情報などは出さない）
fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => tr!("Timed out (no response)"),
        ureq::Error::HostNotFound => tr!("The host was not found"),
        ureq::Error::BodyExceedsLimit(n) => tr!("The response is too large (limit: {n} bytes)", n),
        e => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// 1 回だけ答える HTTP のサーバー。受け取った要求（行、ヘッダー、本文）を返す
    fn serve_once(status: &'static str, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/entry", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut head = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut got = vec![0; len];
            r.read_exact(&mut got).unwrap();
            let mut s = s;
            write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                .unwrap();
            head + &String::from_utf8(got).unwrap()
        });
        (url, h)
    }

    fn wait(j: &mut HttpJobs) -> Vec<(u64, HttpResult)> {
        for _ in 0..500 {
            let r = j.take();
            if !r.is_empty() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("終わらない");
    }

    #[test]
    fn 要求を送り_応答を受け取る() {
        let (url, h) = serve_once("201 Created", "<entry/>");
        let mut j = HttpJobs::default();
        let n = j.start(HttpReq {
            method: "POST".into(),
            url,
            headers: vec![("Authorization".into(), "Basic eDp5".into())],
            body: Some("本文".as_bytes().to_vec()),
            timeout: Duration::from_secs(10),
        });
        assert!(j.is_running(n));
        let r = wait(&mut j);
        assert_eq!(r, vec![(n, HttpResult::Ok { status: 201, body: b"<entry/>".to_vec() })]);
        assert!(!j.is_running(n));
        let got = h.join().unwrap();
        assert!(got.starts_with("POST /entry HTTP/1.1\r\n"), "{got}");
        assert!(got.contains("authorization: Basic eDp5\r\n") || got.contains("Authorization: Basic eDp5\r\n"));
        assert!(got.ends_with("\r\n\r\n本文"), "{got}");
    }

    #[test]
    fn 失敗の状態の番号も本文ごと返し_止めたものは捨てる() {
        let (url, h) = serve_once("404 Not Found", "no such blog");
        let mut j = HttpJobs::default();
        let req = HttpReq { method: "GET".into(), url, headers: vec![], body: None, timeout: Duration::from_secs(10) };
        let n = j.start(req.clone());
        assert_eq!(wait(&mut j), vec![(n, HttpResult::Ok { status: 404, body: b"no such blog".to_vec() })]);
        h.join().unwrap();
        // つながらない
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        drop(l);
        let n = j.start(HttpReq { url, ..req.clone() });
        let r = wait(&mut j);
        assert!(matches!(&r[..], [(m, HttpResult::Err(_))] if *m == n), "{r:?}");
        // 止めたら捨てる
        let (url, h) = serve_once("200 OK", "late");
        let n = j.start(HttpReq { url, ..req });
        assert!(j.cancel(n));
        h.join().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(j.take().is_empty());
    }

    #[test]
    fn この機械の中を見分ける() {
        for h in ["localhost", "127.0.0.1", "127.1.2.3", "[::1]", "LOCALHOST"] {
            assert!(is_loopback(h), "{h}");
        }
        for h in ["example.com", "10.0.0.1", "localhost.example.com", ""] {
            assert!(!is_loopback(h), "{h}");
        }
    }
}
