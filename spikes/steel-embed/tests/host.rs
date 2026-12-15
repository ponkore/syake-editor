//! Steel 組み込みの検証。

use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use steel_embed::host::{EngineKind, ExtensionHost, Job, Outcome};

fn init_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scheme/init.scm")
}

fn host_with_text(text: &str) -> ExtensionHost {
    let mut h = ExtensionHost::start(EngineKind::Standard);
    let t = text.to_string();
    h.query(move |e| {
        e.edit(0, e.rope.byte_len(), &t);
        e.point = 0;
    });
    h
}

fn buffer(h: &mut ExtensionHost) -> String {
    h.query(|e| e.rope.to_string())
}

fn ok(o: Outcome) -> String {
    match o {
        Outcome::Ok(v) => v,
        other => panic!("成功するはずが {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 設定ファイルとコマンド
// ---------------------------------------------------------------------------

#[test]
fn init_file_defines_commands_that_edit_the_buffer() {
    let mut h = host_with_text("abc\n日本語");
    ok(h.run(Job::Load(init_path())).outcome);

    ok(h.run(Job::Command("duplicate-line".into())).outcome);
    assert_eq!(buffer(&mut h), "abc\nabc\n日本語");

    ok(h.run(Job::Command("indent-line".into())).outcome);
    assert_eq!(buffer(&mut h), "abc\n    abc\n日本語");

    ok(h.run(Job::Command("count-lines".into())).outcome);
    assert_eq!(h.query(|e| e.messages.last().cloned()), Some("行数: 3".into()));

    // Marker: Right の Marker は、自分の位置に挿入されるたびに後ろへ動く（"<<" で 2、">>" で 4）
    h.query(|e| e.point = 0);
    assert_eq!(ok(h.run(Job::Command("wrap-with-marker".into())).outcome), "4");
    assert!(buffer(&mut h).starts_with("<<>>abc"));

    let names = h.query(|e| e.commands.keys().cloned().collect::<Vec<_>>());
    assert!(names.contains(&"greet".to_string()));
}

#[test]
fn reloading_the_file_updates_commands_by_name() {
    let dir = std::env::temp_dir().join(format!("steel-embed-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("init.scm");
    let mut h = host_with_text("");

    std::fs::write(&path, r#"(define (helper) "v1") (define-command! "hello" "" (lambda () (insert (helper))))"#).unwrap();
    ok(h.run(Job::Load(path.clone())).outcome);
    ok(h.run(Job::Command("hello".into())).outcome);
    assert_eq!(buffer(&mut h), "v1");

    // ファイルを書き換えて読み直す（設定の保存 → ホットリロード）
    std::fs::write(&path, r#"(define (helper) "v2") (define-command! "hello" "" (lambda () (insert (helper))))"#).unwrap();
    ok(h.run(Job::Load(path)).outcome);
    ok(h.run(Job::Command("hello".into())).outcome);
    assert_eq!(buffer(&mut h), "v1v2", "読み直した定義が、コマンド名で引いたときに使われる");
}

#[test]
fn redefining_only_a_helper_does_not_affect_existing_callers() {
    // Steel のトップレベルの define は新しい束縛を作る。コンパイル済みの呼び出し元は古い関数を使い続ける。
    // （emacs のように「関数を 1 つだけ定義し直せば全体に効く」わけではない。この性質を記録しておくためのテスト）
    let mut h = host_with_text("");
    ok(h.run_eval("(define (helper x) (* x 10)) (define (caller x) (helper x))"));
    ok(h.run_eval("(define (helper x) (* x 100))"));
    assert_eq!(ok(h.run_eval("(caller 1)")), "10", "呼び出し元は古い helper のまま");
    assert_eq!(ok(h.run_eval("(helper 1)")), "100");
    // set! で差し替えても、呼び出し元には反映されない
    ok(h.run_eval("(set! helper (lambda (x) (* x 1000)))"));
    assert_eq!(ok(h.run_eval("(caller 1)")), "10");
}

// ---------------------------------------------------------------------------
// 中断（C-g）
// ---------------------------------------------------------------------------

#[test]
fn infinite_loop_is_interrupted_and_engine_is_reusable() {
    let mut h = host_with_text("");
    let id = h.eval("(define (spin n) (spin (+ n 1))) (spin 0)");
    sleep(Duration::from_millis(50));
    let t = Instant::now();
    assert!(h.cancel(id), "実行中なので中断できる");
    let r = h.wait(id);
    assert_eq!(r.outcome, Outcome::Interrupted);
    assert!(t.elapsed() < Duration::from_millis(100), "中断が遅い: {:?}", t.elapsed());

    // 同じ Engine で次の評価ができる
    assert_eq!(ok(h.run_eval("(+ 1 2)")), "3");
}

#[test]
fn interrupt_escapes_exception_handler() {
    // 中断は通常のエラーとして伝わるので、Scheme の例外ハンドラに捕まる可能性がある。
    // 中断フラグが立ったままなので、ハンドラ内でも再び中断され、外へ抜けることを確認する。
    let mut h = host_with_text("");
    let id = h.eval("(define (spin) (spin)) (with-handler (lambda (e) (spin)) (spin))");
    sleep(Duration::from_millis(30));
    h.cancel(id);
    assert_eq!(h.wait(id).outcome, Outcome::Interrupted);
}

#[test]
fn stale_cancel_does_not_hit_the_next_job() {
    let mut h = host_with_text("");
    let a = h.eval("(+ 1 1)");
    let ra = h.wait(a);
    assert_eq!(ra.outcome, Outcome::Ok("2".into()));
    assert!(!h.cancel(a), "終わったジョブは中断できない（何もしない）");
    // 次のジョブは影響を受けない
    let b = h.eval("(define (count-to n) (let loop ([i 0]) (if (= i n) i (loop (+ i 1))))) (count-to 200000)");
    assert_eq!(h.wait(b).outcome, Outcome::Ok("200000".into()));
}

#[test]
fn native_host_function_honours_cancel_flag() {
    let mut h = host_with_text("");
    // 中断フラグを確認するホスト関数: すぐに止まる
    let id = h.eval("(host-busy 5000)");
    sleep(Duration::from_millis(30));
    let t = Instant::now();
    h.cancel(id);
    assert_eq!(h.wait(id).outcome, Outcome::Interrupted);
    assert!(t.elapsed() < Duration::from_millis(50), "{:?}", t.elapsed());

    // 中断フラグを確認しないホスト関数: 終わるまで止まらない（ネイティブコードの実行中は VM が確認できない）
    let id = h.eval("(host-busy-uncancellable 300) 'finished");
    sleep(Duration::from_millis(30));
    let t = Instant::now();
    h.cancel(id);
    let r = h.wait(id);
    assert!(t.elapsed() >= Duration::from_millis(200), "ネイティブ関数の途中では止まらない");
    // ネイティブ関数から戻った後、次の命令で中断される
    assert_eq!(r.outcome, Outcome::Interrupted);
}

// ---------------------------------------------------------------------------
// エラーと引数の検証
// ---------------------------------------------------------------------------

#[test]
fn errors_are_reported_with_source_location() {
    let mut h = host_with_text("abc");
    for (src, expect) in [
        ("(car 1)", "TypeMismatch"),
        ("(foo", "Parse"),
        ("(undefined-fn 1)", "FreeIdentifier"),
    ] {
        match h.run_eval(src) {
            Outcome::Error(msg) => {
                assert!(msg.contains(expect), "{src}: {msg}");
                assert!(msg.contains("┌─"), "ソースの位置が示される: {msg}");
            }
            other => panic!("{src}: {other:?}"),
        }
    }
    assert!(matches!(h.run(Job::Command("no-such-command".into())).outcome, Outcome::Error(_)));
    // エラーの後も使える
    assert_eq!(ok(h.run_eval("(point-max)")), "3");
}

#[test]
fn contract_violation_is_an_error() {
    let mut h = host_with_text("");
    ok(h.run(Job::Load(init_path())).outcome);
    match h.run_eval(r#"(indent-string "four")"#) {
        Outcome::Error(msg) => assert!(msg.contains("contract"), "{msg}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn host_api_validates_positions() {
    let mut h = host_with_text("あい");
    // 負の数は usize に化けずにエラーになる（ホスト API は isize で受けて検証する）
    assert!(matches!(h.run_eval("(goto-char -1)"), Outcome::Error(m) if m.contains("範囲外")));
    assert!(matches!(h.run_eval("(goto-char 100)"), Outcome::Error(m) if m.contains("範囲外")));
    // 「あ」は 3 バイト。1 は文字の途中
    assert!(matches!(h.run_eval("(goto-char 1)"), Outcome::Error(m) if m.contains("境界")));
    assert_eq!(ok(h.run_eval("(goto-char 3)")), "3");
}
