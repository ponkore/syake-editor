use std::path::{Path, PathBuf};

use syake_buffer::Buffer;
use syake_protocol::msg::{Key, KeyEv, TermInfo, face, style};

use super::files::MISSING_GRACE;
use super::*;
use crate::file;

fn term(cols: u16, rows: u16) -> TermInfo {
    TermInfo { cols, rows, ..Default::default() }
}

/// `text` を入れたバッファ "t" を、ビュー 1（20 桁 × 6 行）に表示した状態
fn ed(text: &str) -> Editor {
    let mut e = Editor::new(std::env::temp_dir());
    let b = e.create_buffer("t", Buffer::from_text(text));
    e.add_view(1, term(20, 6));
    e.switch_to(1, b);
    e
}

/// ビュー `id` を加え、バッファ "t" を表示する
fn view(e: &mut Editor, id: u32) {
    e.add_view(id, term(20, 6));
    let b = e.buffer_by_name("t").unwrap();
    e.switch_to(id, b);
}

fn text(e: &Editor) -> String {
    e.cur(1).buf.text()
}

fn echo(e: &Editor) -> String {
    e.views[&1].echo.clone()
}

fn lc(e: &Editor) -> (usize, usize) {
    e.line_col(1, e.point(1))
}

/// キーの表記の並び（`"C-x C-f"`）を押す
fn keys(e: &mut Editor, spec: &str) {
    for k in spec.split(' ') {
        let ev = keymap::parse_key(k);
        e.key(1, 0, &ev);
    }
}

fn typing(e: &mut Editor, view: u32, s: &str) {
    for c in s.chars() {
        let ev = if c == '\n' { KeyEv::plain(Key::Enter) } else { KeyEv::ch(c) };
        e.key(view, 0, &ev);
    }
}

fn mode_line(e: &mut Editor) -> String {
    e.resize(1, 100, 6);
    let (rows, _) = e.render(1).unwrap();
    rows[rows.len() - 2][0].text.clone()
}

/// エコー領域かミニバッファの行（100 桁の端末で。completion の候補があれば、その上の行）
fn echo_line(e: &mut Editor) -> String {
    e.resize(1, 100, 6);
    let s = screen(e);
    s[e.views[&1].text_rows() + 1].clone()
}

/// 画面の行（スパンをつないだもの。行末の空白は除く）
fn screen_trim(e: &mut Editor) -> Vec<String> {
    screen(e).into_iter().map(|s| s.trim_end().to_string()).collect()
}

/// 画面の行（スパンをつないだもの）
fn screen(e: &mut Editor) -> Vec<String> {
    let (rows, _) = e.render(1).unwrap();
    rows.iter().map(|r| r.iter().map(|s| s.text.as_str()).collect()).collect()
}

// ---------------------------------------------------------------------------
// 移動と編集
// ---------------------------------------------------------------------------

#[test]
fn 挿入と削除と行の結合() {
    let mut e = ed("ab\ncd\n");
    keys(&mut e, "C-n");
    typing(&mut e, 1, "日");
    assert_eq!(text(&e), "ab\n日cd\n");
    keys(&mut e, "DEL DEL");
    assert_eq!(text(&e), "abcd\n");
    assert_eq!(lc(&e), (0, 2));
    keys(&mut e, "RET");
    assert_eq!(text(&e), "ab\ncd\n");
    keys(&mut e, "C-d");
    assert_eq!(text(&e), "ab\nd\n");
    keys(&mut e, "C-o");
    assert_eq!((text(&e), lc(&e)), ("ab\n\nd\n".into(), (1, 0)), "C-o はポイントを動かさない");
}

#[test]
fn 上下の移動は列を保つ() {
    let mut e = ed("abcdef\nx\nabcdef\n");
    keys(&mut e, "C-e C-n");
    assert_eq!(lc(&e), (1, 1));
    keys(&mut e, "C-n");
    assert_eq!(lc(&e), (2, 6));
    keys(&mut e, "C-b C-p C-p");
    assert_eq!(lc(&e), (0, 5), "左右に動いたら、その列を保つ");
    // タブと全角は表示上の桁で合わせる
    let mut e = ed("\tx\n日本語\n");
    keys(&mut e, "C-e C-n");
    assert_eq!(lc(&e), (1, 3));
    keys(&mut e, "C-a C-f C-p");
    assert_eq!(lc(&e), (0, 0), "桁 2 はタブの途中なので、タブの前");
}

#[test]
fn 先頭と末尾では止まって知らせる() {
    let mut e = ed("ab\n");
    keys(&mut e, "C-b");
    assert_eq!(echo(&e), "バッファの先頭");
    keys(&mut e, "C-p");
    assert_eq!(echo(&e), "バッファの先頭");
    keys(&mut e, "M->");
    assert_eq!(e.point(1), 3);
    keys(&mut e, "C-f");
    assert_eq!(echo(&e), "バッファの末尾");
    keys(&mut e, "C-a");
    assert_eq!(echo(&e), "", "次のコマンドでエコー領域を消す");
}

#[test]
fn 単語の移動は文字の種類で区切る() {
    let mut e = ed("foo_bar  日本語のテキスト。end\n");
    keys(&mut e, "M-f");
    assert_eq!(lc(&e), (0, 3));
    keys(&mut e, "M-f");
    assert_eq!(lc(&e), (0, 7));
    keys(&mut e, "M-f");
    assert_eq!(lc(&e), (0, 12), "漢字の後ろ");
    keys(&mut e, "M-f M-f");
    assert_eq!(lc(&e), (0, 17), "ひらがな、カタカナ");
    keys(&mut e, "M-b M-b");
    assert_eq!(lc(&e), (0, 12));
    keys(&mut e, "M-d");
    assert_eq!(text(&e), "foo_bar  日本語テキスト。end\n");
    keys(&mut e, "M-DEL");
    assert_eq!(text(&e), "foo_bar  テキスト。end\n");
}

#[test]
fn 段落とバッファの端() {
    let mut e = ed("a\nb\n\nc\nd\n\n\ne\n");
    keys(&mut e, "M-}");
    assert_eq!(lc(&e), (2, 0));
    keys(&mut e, "M-}");
    assert_eq!(lc(&e), (5, 0));
    keys(&mut e, "M-}");
    assert_eq!(lc(&e), (8, 0), "最後の段落の後ろはバッファの末尾");
    keys(&mut e, "M-{ M-{");
    assert_eq!(lc(&e), (2, 0));
    keys(&mut e, "M-<");
    assert_eq!(e.point(1), 0);
    keys(&mut e, "C-x C-x");
    assert_eq!(lc(&e), (2, 0), "M-< は元の位置にマークを置く");
}

#[test]
fn 数引数() {
    let mut e = ed("abcdefghij\n");
    keys(&mut e, "C-u C-f");
    assert_eq!(lc(&e), (0, 4));
    keys(&mut e, "M-3 C-f");
    assert_eq!(lc(&e), (0, 7));
    keys(&mut e, "C-u 2 C-b");
    assert_eq!(lc(&e), (0, 5));
    keys(&mut e, "M-- C-f");
    assert_eq!(lc(&e), (0, 4));
    keys(&mut e, "C-u 1 2 x");
    assert_eq!(text(&e), "abcdxxxxxxxxxxxxefghij\n");
    keys(&mut e, "C-u 3 -");
    assert_eq!(text(&e).matches('-').count(), 3, "数字の後の - は文字");
    keys(&mut e, "C-u - C-b");
    assert_eq!(lc(&e), (0, 20), "C-u の直後の - は負の数引数");
}

#[test]
fn 空白と行の結合と入れ替え() {
    let mut e = ed("a   b\n    c\n");
    keys(&mut e, "C-f C-f M-SPC");
    assert_eq!(text(&e), "a b\n    c\n");
    keys(&mut e, "M-\\");
    assert_eq!(text(&e), "ab\n    c\n");
    keys(&mut e, "C-n M-^");
    assert_eq!((text(&e), lc(&e)), ("ab c\n".into(), (0, 2)));
    keys(&mut e, "C-t");
    assert_eq!(text(&e), "a bc\n");
    keys(&mut e, "C-e C-t");
    assert_eq!(text(&e), "a cb\n", "行末では前の 2 文字");
    keys(&mut e, "C-n M-m");
    let mut e = ed("  \tfoo\n");
    keys(&mut e, "C-e M-m");
    assert_eq!(lc(&e), (0, 3));
}

#[test]
fn 大文字と小文字() {
    let mut e = ed("hello world foo\n");
    keys(&mut e, "M-u");
    assert_eq!(text(&e), "HELLO world foo\n");
    keys(&mut e, "M-c");
    assert_eq!(text(&e), "HELLO World foo\n");
    keys(&mut e, "M-b M-b M-l");
    assert_eq!(text(&e), "hello World foo\n");
    assert_eq!(lc(&e), (0, 5));
}

#[test]
fn 読み取り専用のバッファは変えない() {
    let mut e = ed("x");
    e.cur_mut(1).read_only = true;
    typing(&mut e, 1, "a");
    assert_eq!(text(&e), "x");
    assert_eq!(echo(&e), "t は読み取り専用");
    assert!(mode_line(&mut e).contains("-:%%-"));
}

#[test]
fn quoted_insert() {
    let mut e = ed("");
    keys(&mut e, "C-q C-m C-q TAB C-q ESC");
    assert_eq!(text(&e), "\r\t\x1b");
}

// ---------------------------------------------------------------------------
// kill と yank、マーク
// ---------------------------------------------------------------------------

#[test]
fn kill_したらクリップボードに書き_c_y_の前にほかのアプリのものを読む() {
    let mut e = ed("abc\ndef\n");
    let clip = e.clipboard.fake();
    // 続けて kill したら、つないだ全体を書く。OSC 52 はクライアントごとに最後のものだけ
    keys(&mut e, "C-k C-k");
    assert_eq!(clip.lock().unwrap().as_deref(), Some("abc\n"));
    assert_eq!(e.osc52, [(1, "abc\n".to_string())]);
    // 自分が書いたものは、読んでも kill ring に足さない
    keys(&mut e, "C-y");
    assert_eq!(e.kill_ring.len(), 1);
    assert_eq!(text(&e), "abc\ndef\n");
    // ほかのアプリでコピーした（改行は \n にそろえる）
    *clip.lock().unwrap() = Some("外から\r\n".into());
    keys(&mut e, "C-y");
    assert_eq!(text(&e), "abc\n外から\ndef\n");
    assert_eq!(e.kill_ring, ["外から\n", "abc\n"]);
    // 同じ内容では、もう足さない。M-y で前の kill に替えられる
    keys(&mut e, "C-y M-y");
    assert_eq!(e.kill_ring.len(), 2);
    assert_eq!(text(&e), "abc\n外から\nabc\ndef\n");
    // M-w も書く
    keys(&mut e, "M-< C-SPC C-f M-w");
    assert_eq!(clip.lock().unwrap().as_deref(), Some("a"));
}

#[test]
fn クリップボードは設定で切れる() {
    let mut e = ed("abc\n");
    let clip = e.clipboard.fake();
    e.global.clipboard_os = false;
    e.views.get_mut(&1).unwrap().settings.clipboard_osc52 = false;
    keys(&mut e, "C-k");
    assert_eq!(*clip.lock().unwrap(), None);
    assert!(e.osc52.is_empty());
    *clip.lock().unwrap() = Some("外".into());
    keys(&mut e, "C-y");
    assert_eq!(text(&e), "abc\n", "読まない");
}

#[test]
fn 続けた_kill_はまとめて_yank_する() {
    let mut e = ed("one\ntwo\nthree\n");
    keys(&mut e, "C-k C-k C-k");
    assert_eq!(text(&e), "\nthree\n");
    assert_eq!(e.kill_ring, vec!["one\ntwo".to_string()], "C-k を続けると追記する");
    keys(&mut e, "C-n C-k");
    assert_eq!(e.kill_ring, vec!["three".to_string(), "one\ntwo".into()], "間に別のコマンドがあれば、新しく入れる");
    assert_eq!(text(&e), "\n\n");
    keys(&mut e, "C-y");
    assert_eq!(text(&e), "\nthree\n");
    keys(&mut e, "M-y");
    assert_eq!(text(&e), "\none\ntwo\n");
    keys(&mut e, "M-y");
    assert_eq!(text(&e), "\nthree\n", "kill ring を一巡する");
    keys(&mut e, "C-f M-y");
    assert_eq!(echo(&e), "直前のコマンドが yank ではない");
}

#[test]
fn 空白だけの行末は改行まで_kill_する() {
    let mut e = ed("ab  \ncd\n");
    keys(&mut e, "C-f C-f C-k");
    assert_eq!(text(&e), "abcd\n");
    let mut e = ed("a\nb\nc\n");
    keys(&mut e, "C-u 2 C-k");
    assert_eq!(text(&e), "c\n", "数引数は行の数");
    keys(&mut e, "C-y");
    assert_eq!(text(&e), "a\nb\nc\n");
}

#[test]
fn リージョンの_kill_と_copy() {
    let mut e = ed("hello world\n");
    keys(&mut e, "C-SPC M-f");
    assert!(e.cur(1).mark_active);
    let s = screen(&mut e);
    assert_eq!(s[0], "hello world");
    let (rows, _) = e.render(1).unwrap();
    assert_eq!(rows[0][0].style, style::REGION);
    keys(&mut e, "M-w");
    assert!(!e.cur(1).mark_active, "コピーしたらリージョンを解く");
    keys(&mut e, "C-e C-y");
    assert_eq!(text(&e), "hello worldhello\n");
    keys(&mut e, "C-a C-SPC C-f C-f C-w");
    assert_eq!(text(&e), "llo worldhello\n");
    keys(&mut e, "C-x h");
    assert_eq!((e.point(1), e.mark(1)), (0, Some(15)));
    keys(&mut e, "C-g");
    assert!(!e.cur(1).mark_active);
    assert_eq!(echo(&e), "Quit");
}

#[test]
fn テキストを変えたらリージョンを解く() {
    let mut e = ed("abc\n");
    keys(&mut e, "C-SPC C-f");
    assert!(e.cur(1).mark_active);
    typing(&mut e, 1, "x");
    assert!(!e.cur(1).mark_active);
    keys(&mut e, "C-SPC C-SPC");
    assert!(!e.cur(1).mark_active, "C-SPC を 2 回で解く");
}

// ---------------------------------------------------------------------------
// undo
// ---------------------------------------------------------------------------

#[test]
fn 続けた入力は_20_文字ずつ_undo_する() {
    let mut e = ed("");
    typing(&mut e, 1, &"a".repeat(25));
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "a".repeat(20));
    keys(&mut e, "C-_");
    assert_eq!(text(&e), "");
    assert_eq!(e.point(1), 0);
    keys(&mut e, "C-/");
    assert_eq!(echo(&e), "これ以上 undo できない");
    // C-M-_ で redo。ポイントは最後の編集の後ろ
    e.key(1, 0, &KeyEv { key: Key::Char('_'), ctrl: true, alt: true });
    assert_eq!((text(&e), e.point(1)), ("a".repeat(20), 20));
}

#[test]
fn 移動をはさむと_undo_は分かれ_ポイントは編集の前に戻る() {
    let mut e = ed("hello\n");
    keys(&mut e, "C-e");
    typing(&mut e, 1, "!!");
    keys(&mut e, "C-a");
    typing(&mut e, 1, ">");
    keys(&mut e, "C-e C-/");
    assert_eq!((text(&e), e.point(1)), ("hello!!\n".into(), 0));
    keys(&mut e, "C-/");
    assert_eq!((text(&e), e.point(1)), ("hello\n".into(), 5));
}

// ---------------------------------------------------------------------------
// キーの入力
// ---------------------------------------------------------------------------

#[test]
fn プレフィックスと未定義のキー() {
    let mut e = ed("");
    keys(&mut e, "C-x");
    assert_eq!(echo(&e), "C-x-");
    keys(&mut e, "C-z");
    assert_eq!(echo(&e), "C-x C-z は未定義");
    keys(&mut e, "C-u");
    assert_eq!(echo(&e), "C-u 4-");
    keys(&mut e, "C-x");
    assert_eq!(echo(&e), "C-u 4- C-x-");
    keys(&mut e, "C-g");
    assert!(e.views[&1].keys.is_empty() && e.views[&1].arg.is_none());
}

#[test]
fn キーのコマンドを見せる() {
    let mut e = ed("");
    keys(&mut e, "C-h k C-x C-f");
    assert_eq!(echo(&e), "C-x C-f は find-file: ファイルを開く");
    keys(&mut e, "C-h k a");
    assert_eq!(echo(&e), "a は self-insert-command: 打った文字を入れる");
    keys(&mut e, "C-h k C-x C-z");
    assert_eq!(echo(&e), "C-x C-z は未定義");
    assert_eq!(text(&e), "", "コマンドは実行しない");
}

#[test]
fn esc_は次のキーを_meta_にする() {
    let mut e = ed("foo bar\n");
    keys(&mut e, "ESC f");
    assert_eq!(lc(&e), (0, 3));
    keys(&mut e, "ESC >");
    assert_eq!(lc(&e), (1, 0));
    keys(&mut e, "ESC ESC");
    // ESC ESC は M-ESC（未定義）
    assert_eq!(echo(&e), "M-ESC は未定義");
    // C-[ も ESC と同じ
    keys(&mut e, "M-< C-[ f");
    assert_eq!(lc(&e), (0, 3));
    keys(&mut e, "C-[ x");
    assert_eq!(e.views[&1].mini.as_ref().map(|m| m.prompt.as_str()), Some("M-x "));
    keys(&mut e, "C-g");
}

#[test]
fn m_x_で名前からコマンドを実行する() {
    let mut e = ed("abc\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "move-end-of-line");
    keys(&mut e, "RET");
    assert_eq!(lc(&e), (0, 3));
    assert_eq!(echo(&e), "このコマンドは C-e でも実行できる");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "zzz");
    keys(&mut e, "RET");
    assert!(e.views[&1].mini.is_some(), "候補に無い名前では決めない");
    assert!(echo_line(&mut e).contains("[一致する候補が無い]"), "{}", echo_line(&mut e));
    keys(&mut e, "C-g");
    // 履歴
    keys(&mut e, "M-x");
    typing(&mut e, 1, "forward-char");
    keys(&mut e, "RET M-x M-p M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "move-end-of-line");
    keys(&mut e, "M-n");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "forward-char");
    keys(&mut e, "C-g");
    assert!(e.views[&1].mini.is_none());
}

#[test]
fn 空にして保存したら_ファイルを消すか尋ねる() {
    let t = Tmp::new("delete-empty");
    let open = |e: &mut Editor, n: &str| {
        std::fs::write(t.path(n), "x\n").unwrap();
        e.find_file(1, &t.path(n), false);
    };
    let clear = "C-x h C-w";
    let mut e = ed("");
    // 既定では尋ねない
    open(&mut e, "a.txt");
    keys(&mut e, clear);
    keys(&mut e, "C-x C-s");
    assert!(e.views[&1].mini.is_none());
    assert_eq!(std::fs::read(t.path("a.txt")).unwrap(), b"");
    e.global.delete_empty = true;
    // 空でなければ尋ねない
    typing(&mut e, 1, "y");
    keys(&mut e, "C-x C-s");
    assert!(e.views[&1].mini.is_none());
    // n なら、空のファイルを残す
    keys(&mut e, clear);
    keys(&mut e, "C-x C-s");
    assert!(echo_line(&mut e).starts_with("a.txt は空。ファイルを消して"), "{}", echo_line(&mut e));
    keys(&mut e, "n");
    assert!(echo(&e).ends_with("a.txt を保存した"), "{}", echo(&e));
    assert_eq!((e.cur(1).name.as_str(), t.path("a.txt").exists()), ("a.txt", true));
    // y なら、消して閉じる
    typing(&mut e, 1, "z");
    keys(&mut e, "C-x C-s");
    keys(&mut e, clear);
    keys(&mut e, "C-x C-s y");
    assert!(!t.path("a.txt").exists());
    assert!(e.buffer_by_name("a.txt").is_none());
    assert!(echo(&e).ends_with("a.txt を消した"), "{}", echo(&e));
    // 尋ねている間に、外部で書かれていれば消さない
    open(&mut e, "b.txt");
    keys(&mut e, clear);
    keys(&mut e, "C-x C-s");
    std::fs::write(t.path("b.txt"), "agent").unwrap();
    keys(&mut e, "y");
    assert_eq!(std::fs::read(t.path("b.txt")).unwrap(), b"agent");
    assert_eq!(echo(&e), "b.txt は、保存した後で変わったので消さなかった");
    // C-x s の途中でも尋ね、その後で残りを続ける
    let mut e = ed("");
    e.global.delete_empty = true;
    for n in ["c.txt", "d.txt"] {
        open(&mut e, n);
        keys(&mut e, clear);
    }
    keys(&mut e, "C-x s y y y y");
    assert!(!t.path("c.txt").exists() && !t.path("d.txt").exists(), "{}", echo(&e));
    assert!(e.views[&1].mini.is_none());
    // --wait で開いたファイルでは尋ねない
    std::fs::write(t.path("msg"), "x").unwrap();
    e.open_file(1, &t.path("msg"), true);
    keys(&mut e, clear);
    keys(&mut e, "C-x C-s");
    assert!(e.views[&1].mini.is_none());
    assert!(t.path("msg").exists());
}

#[test]
fn 前に打ったものを_c_r_で並べて選ぶ() {
    let t = Tmp::new("history-pick");
    let start = || {
        let mut e = ed("one two three\n");
        e.minibuffer_history_dir = Some(t.path("h"));
        e
    };
    let shown = |e: &Editor| -> Vec<String> {
        let c = e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap();
        (0..c.shown.len()).map(|i| c.cand(i).text.clone()).collect()
    };
    let input = |e: &Editor| e.views[&1].mini.as_ref().map(|m| m.text.clone());
    let mut e = start();
    // 履歴が無ければ知らせるだけ
    keys(&mut e, "M-% C-r");
    assert_eq!((echo(&e).as_str(), input(&e).as_deref()), ("入力の履歴は無い", Some("")));
    keys(&mut e, "C-g");
    for (from, to) in [("one", "eins"), ("two", "zwei"), ("three", "drei")] {
        keys(&mut e, "M-< M-%");
        typing(&mut e, 1, &format!("{from}\n{to}\n"));
        keys(&mut e, "q");
    }
    // 置き換える文字列: 新しい順。C-r で 1 つ古いものへ。選んでいる間も、置き換える所を見せる
    keys(&mut e, "M-< M-% C-r");
    assert_eq!(shown(&e), ["three", "two", "one"]);
    assert!(echo_line(&mut e).contains("履歴: "), "{}", echo_line(&mut e));
    keys(&mut e, "C-r");
    e.render(1).unwrap();
    assert_eq!(e.replace_hits(1, 0..14).first(), Some(&(4..7)));
    keys(&mut e, "RET");
    assert_eq!(input(&e).as_deref(), Some("two"), "入力に入るだけで、まだ決めない");
    keys(&mut e, "RET");
    // 置き換えた後の文字列: 打ってある文字列で絞り込む。C-g なら、打ってあったものに戻る
    typing(&mut e, 1, "ei");
    keys(&mut e, "C-r");
    assert_eq!(shown(&e), ["drei", "zwei", "eins"]);
    keys(&mut e, "C-g");
    assert_eq!(input(&e).as_deref(), Some("ei"));
    typing(&mut e, 1, "n");
    keys(&mut e, "C-r");
    assert_eq!(shown(&e), ["eins"]);
    keys(&mut e, "RET RET y");
    assert_eq!(text(&e), "one eins three\n");
    // 一致しない絞り込みは、決められない
    keys(&mut e, "M-< M-% C-r");
    typing(&mut e, 1, "zzz\n");
    assert_eq!((echo(&e).as_str(), input(&e).as_deref()), ("一致する候補が無い", Some("zzz")));
    keys(&mut e, "C-g C-g");
    assert!(input(&e).is_none());

    // 検索: C-s のすぐ後の C-r で選ぶ
    for s in ["one", "three"] {
        keys(&mut e, "M-< C-s");
        typing(&mut e, 1, s);
        keys(&mut e, "RET");
    }
    keys(&mut e, "M-< C-s C-r");
    assert_eq!(shown(&e), ["three", "one"]);
    keys(&mut e, "C-g");
    assert!(input(&e).is_none());
    assert_eq!(isearch_prompt(&mut e), "I-search: ", "検索に戻る");
    keys(&mut e, "C-r RET");
    assert_eq!(isearch_prompt(&mut e), "I-search: three");
    assert_eq!(e.point(1), 14);
    // 打った後の C-r は、これまでどおり後ろ向き。M-p なら、打った後でも、C-r で始めても選べる
    keys(&mut e, "C-r");
    assert_eq!(isearch_prompt(&mut e), "I-search backward: three");
    keys(&mut e, "RET C-r M-p M-p RET");
    assert_eq!((isearch_prompt(&mut e).as_str(), e.point(1)), ("I-search backward: one", 0));
    keys(&mut e, "RET");
    // 正規表現の履歴は別
    keys(&mut e, "C-M-s C-r");
    assert_eq!(echo(&e), "入力の履歴は無い");
    keys(&mut e, "C-g");
    // 起動し直しても残っている
    let mut e = start();
    keys(&mut e, "C-s C-s");
    assert_eq!(isearch_prompt(&mut e), "I-search: one");
}

#[test]
fn 拡張の入力でも_c_r_で履歴から選ぶ() {
    let (mut e, _t) = ext_ed("", "");
    let ask = r#"(read-string "名前: " (lambda (s) (message (string-append "答え " s))) '(history . "names"))"#;
    for s in ["taro", "jiro"] {
        eval(&mut e, ask);
        typing(&mut e, 1, &format!("{s}\n"));
    }
    eval(&mut e, ask);
    keys(&mut e, "C-r C-r RET");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "taro");
    keys(&mut e, "RET");
    assert_eq!(echo(&e), "答え taro");
}

#[test]
fn 最近使ったファイルから選んで開く() {
    let t = Tmp::new("recent");
    for n in ["a.txt", "b.txt", "c.txt", "msg.txt"] {
        std::fs::write(t.path(n), n).unwrap();
    }
    let store = t.path("recent-files");
    let start = || {
        let mut e = ed("");
        e.recent_file = Some(store.clone());
        e
    };
    let shown = |e: &Editor| -> Vec<String> {
        let c = e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap();
        (0..c.shown.len()).map(|i| c.cand(i).text.rsplit(['/', '\\']).next().unwrap().to_string()).collect()
    };
    let mut e = start();
    keys(&mut e, "C-x C-r");
    assert_eq!(echo(&e), "最近使ったファイルは無い");
    for n in ["a.txt", "b.txt", "c.txt"] {
        e.find_file(1, &t.path(n), false);
    }
    // 新しい順。いま表示しているものは最後
    keys(&mut e, "C-x C-r");
    assert_eq!(shown(&e), ["b.txt", "a.txt", "c.txt"]);
    assert!(echo_line(&mut e).contains("最近使ったファイル: "), "{}", echo_line(&mut e));
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "b.txt", "RET だけなら、1 つ前のファイル");
    // C-x b で戻っても、いちばん新しいものになる
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "a.txt\n");
    keys(&mut e, "C-x C-r");
    assert_eq!(shown(&e), ["b.txt", "c.txt", "a.txt"]);
    // 打って絞り込む
    typing(&mut e, 1, "c.t");
    assert_eq!(shown(&e), ["c.txt"]);
    keys(&mut e, "C-g");
    // --wait で開いたファイルは残さない
    e.open_file(1, &t.path("msg.txt"), true);
    assert_eq!(e.cur(1).name, "msg.txt");
    keys(&mut e, "C-x C-r");
    assert_eq!(shown(&e), ["a.txt", "b.txt", "c.txt"]);
    keys(&mut e, "C-g");
    // 次に起動したときも出る。消えたファイルは出さない
    std::fs::remove_file(t.path("b.txt")).unwrap();
    let mut e = start();
    keys(&mut e, "C-x C-r");
    assert_eq!(shown(&e), ["a.txt", "c.txt"]);
    keys(&mut e, "C-n RET");
    assert_eq!(text(&e), "c.txt");
    // 残す数。0 なら残さない
    e.global.recent_max = 1;
    keys(&mut e, "C-x C-r");
    assert_eq!(shown(&e), ["c.txt"]);
    assert_eq!(std::fs::read_to_string(&store).unwrap().lines().count(), 1, "多すぎれば書き直す");
    keys(&mut e, "C-g");
    e.global.recent_max = 0;
    e.find_file(1, &t.path("a.txt"), false);
    assert_eq!(std::fs::read_to_string(&store).unwrap().lines().count(), 1);
    keys(&mut e, "C-x C-r");
    assert_eq!(echo(&e), "最近使ったファイルを残していない（files.recent_max が 0）");
}

#[test]
fn ミニバッファの履歴をファイルに残し_次に起動したときに使う() {
    let t = Tmp::new("mini-hist");
    // 前に動かしたときに残したもの（多すぎれば、古いものを捨てて書き直す）
    std::fs::write(t.path("command"), "old-1\nold-2\nold-3\n").unwrap();
    let mut e = ed("abc\nx\n");
    e.minibuffer_history_dir = Some(t.0.clone());
    e.global.minibuffer_history_size = 2;
    keys(&mut e, "M-x M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "old-3", "ファイルの履歴を新しい順に出す");
    assert_eq!(std::fs::read_to_string(t.path("command")).unwrap(), "old-2\nold-3\n", "多すぎれば古いものを捨てる");
    keys(&mut e, "M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "old-2");
    keys(&mut e, "C-g");
    // 決めたものはファイルの末尾に足す
    keys(&mut e, "M-x");
    typing(&mut e, 1, "end-of-buffer");
    keys(&mut e, "RET");
    assert_eq!(std::fs::read_to_string(t.path("command")).unwrap(), "old-2\nold-3\nend-of-buffer\n");
    // 種類ごとに分ける。改行を含む入力（C-y で入れた kill ring）も 1 行に収める
    keys(&mut e, "M-< C-k C-k");
    keys(&mut e, "M-%");
    typing(&mut e, 1, "x");
    keys(&mut e, "RET C-y RET q");
    assert_eq!(std::fs::read_to_string(t.path("replace-from")).unwrap(), "x\n");
    assert_eq!(std::fs::read_to_string(t.path("replace-to")).unwrap(), "abc\\n\n");
    // そのときの候補から選ぶだけの種類（文字コード）は、ファイルに残さない
    keys(&mut e, "C-x RET r");
    typing(&mut e, 1, "utf-8");
    keys(&mut e, "RET");
    assert!(!t.path("coding").exists());
    // 0 なら残さない（メモリには残る）
    e.global.minibuffer_history_size = 0;
    keys(&mut e, "M-x");
    typing(&mut e, 1, "forward-char");
    keys(&mut e, "RET M-x M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "forward-char");
    keys(&mut e, "C-g");
    assert_eq!(std::fs::read_to_string(t.path("command")).unwrap(), "old-2\nold-3\nend-of-buffer\n");
    // ファイルには同じものが重なる（追記するだけ）ので、読むときに新しい 1 つだけ残して書き直す
    e.global.minibuffer_history_size = 100;
    std::fs::write(t.path("eval"), "(+ 1 2)\n(foo)\n(+ 1 2)\n").unwrap();
    keys(&mut e, "M-: M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "(+ 1 2)");
    keys(&mut e, "M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "(foo)");
    keys(&mut e, "M-p");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().text, "(foo)", "同じものは 1 つ");
    keys(&mut e, "C-g");
    assert_eq!(std::fs::read_to_string(t.path("eval")).unwrap(), "(foo)\n(+ 1 2)\n");
}

#[test]
fn ミニバッファの編集() {
    let mut e = ed("1\n2\n3\n4\n");
    keys(&mut e, "M-g g");
    typing(&mut e, 1, "13");
    keys(&mut e, "C-b C-d 2 C-a DEL C-e");
    let s = screen(&mut e);
    assert_eq!(s[5], "Goto line（1）: 12");
    assert_eq!(e.render(1).unwrap().1, (18, 5), "カーソルはミニバッファの中");
    keys(&mut e, "DEL RET");
    assert_eq!(lc(&e), (0, 0));
    assert_eq!(e.mark(1), Some(0));
    keys(&mut e, "M-3 M-g M-g");
    assert_eq!(lc(&e), (2, 0), "数引数があれば尋ねない");
}

// ---------------------------------------------------------------------------
// 複数のクライアントと複数のバッファ
// ---------------------------------------------------------------------------

#[test]
fn ほかのクライアントの編集でポイントがずれない() {
    let mut e = ed("abc\ndef\n");
    view(&mut e, 2);
    // クライアント 2 は "def" の "e" の前にいる
    e.key(2, 0, &KeyEv::ctrl('n'));
    e.key(2, 0, &KeyEv::ctrl('f'));
    assert_eq!(e.line_col(2, e.point(2)), (1, 1));
    // クライアント 1 が先頭に 3 行入れる
    typing(&mut e, 1, "x\ny\n\n");
    let p2 = e.point(2);
    assert_eq!(e.cur(2).buf.slice(p2..p2 + 1), "e", "同じ文字の前に留まる");
    assert_eq!(e.line_col(2, p2), (4, 1));
    // クライアント 2 のいる行を、クライアント 1 が消す
    keys(&mut e, "C-n C-d C-d C-d C-d");
    assert_eq!(text(&e), "x\ny\n\nabc\n");
    assert_eq!(e.line_col(2, e.point(2)), (4, 0), "消された範囲の中にいたら、その位置に寄る");
    e.remove_view(2);
    // 残るのは、バッファのポイント、マーク、ビュー 1 のポイント
    assert_eq!(e.cur(1).buf.anchors(Buffer::MARKS).len(), 3, "去ったクライアントのポイントは消す");
}

#[test]
fn バッファを切り替え_閉じる() {
    let mut e = ed("buffer t\n");
    keys(&mut e, "C-e");
    keys(&mut e, "C-x b");
    assert!(echo_line(&mut e).ends_with("Switch to buffer（*scratch*）: "), "{}", echo_line(&mut e));
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, SCRATCH);
    // 無い名前なら作る
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "new");
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "new");
    typing(&mut e, 1, "abc");
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "t");
    keys(&mut e, "RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("t", (0, 8)), "バッファごとのポイントを覚えている");
    // 別のビューは、閉じたバッファの代わりに別のバッファを表示する
    view(&mut e, 2);
    keys(&mut e, "C-x k RET");
    assert_ne!(e.cur(1).name, "t");
    assert_ne!(e.cur(2).name, "t");
    assert!(e.buffer_by_name("t").is_none());
    // C-x C-b は同梱の拡張の一覧（下の「バッファの一覧」のテスト）
    keys(&mut e, "C-h k C-x C-b");
    assert!(echo(&e).starts_with("C-x C-b は list-buffers"), "{}", echo(&e));
}

#[test]
fn 最後のバッファを閉じたら_scratch_を作る() {
    let mut e = Editor::new(std::env::temp_dir());
    e.add_view(1, term(20, 6));
    keys(&mut e, "C-x k RET");
    assert_eq!(e.cur(1).name, SCRATCH);
    assert_eq!(e.bufs.len(), 1);
}

#[test]
fn メッセージを_messages_に残す() {
    let mut e = ed("");
    keys(&mut e, "C-b");
    keys(&mut e, "C-x b");
    typing(&mut e, 1, MESSAGES);
    keys(&mut e, "RET");
    assert_eq!(text(&e), "バッファの先頭\n");
    typing(&mut e, 1, "x");
    assert_eq!(text(&e), "バッファの先頭\n*Messages* は読み取り専用\n");
    assert!(echo(&e).contains("読み取り専用"));
    assert!(!e.cur(1).buf.can_undo(), "*Messages* の編集は undo しない");
}

#[test]
fn 同じ名前のバッファには番号を付ける() {
    let mut e = ed("");
    let a = e.create_buffer("a.txt", Buffer::new());
    let b = e.create_buffer("a.txt", Buffer::new());
    assert_eq!((e.bufs[&a].name.as_str(), e.bufs[&b].name.as_str()), ("a.txt", "a.txt<2>"));
}

// ---------------------------------------------------------------------------
// 描画
// ---------------------------------------------------------------------------

#[test]
fn 変わった行だけを送る() {
    let mut e = ed("one\ntwo\nthree\n");
    e.resize(1, 40, 6);
    let f = e.frame(1).unwrap();
    assert!(f.full);
    assert_eq!(f.rows.len(), 6);
    assert!(e.frame(1).is_none(), "変化が無ければ送らない");
    e.key(1, 1, &KeyEv::ch('X'));
    let f = e.frame(1).unwrap();
    assert!(!f.full);
    assert_eq!(f.ack, 1);
    // 1 行目とモードライン（C の値が変わる）
    assert_eq!(f.rows.iter().map(|r| r.0).collect::<Vec<_>>(), vec![0, 4]);
    // 画面が変わらなくても ack は届ける
    e.ack(1, 2);
    let f = e.frame(1).unwrap();
    assert_eq!((f.ack, f.rows.len()), (2, 0));
}

// ---------------------------------------------------------------------------
// シェルのコマンド（M-!、M-|、M-&）。本物のシェル（Unix は $SHELL、Windows は cmd.exe）で動かす
// ---------------------------------------------------------------------------

fn shell(e: &mut Editor, k: &str, command: &str) {
    keys(e, k);
    typing(e, 1, &format!("{command}\n"));
    e.shell_wait();
}

#[test]
fn m_bang_の出力は_1_行ならエコー領域_2_行以上ならほかのウィンドウ() {
    let mut e = ed("abc\n");
    shell(&mut e, "M-!", "echo hello");
    assert_eq!(echo(&e), "hello");
    let out = e.buffer_by_name(shell::OUTPUT).unwrap();
    assert_eq!(e.bufs[&out].buf.text(), "hello\n");
    assert!(e.views[&1].wins.others.is_empty(), "1 行なら分けない");
    // 2 行以上なら、ウィンドウを分けて出す（選んでいるのは元のウィンドウ）
    shell(&mut e, "M-!", "echo a&& echo b");
    assert_eq!(e.bufs[&out].buf.text(), "a\nb\n");
    assert_eq!(e.cur(1).name, "t");
    assert!(e.views[&1].shows(out));
    assert_eq!(echo(&e), "出力は 2 行（*Shell Command Output*）");
    // 終了コード
    shell(&mut e, "M-!", "exit 3");
    assert_eq!(echo(&e), "（シェルのコマンドは終了コード 3。出力は無い）");
    shell(&mut e, "M-!", "echo x&& exit 2");
    assert_eq!(echo(&e), "x（終了コード 2）");
    // 起動できないシェル
    e.global.shell_program = vec!["syake-no-such-shell".into(), "-c".into()];
    shell(&mut e, "M-!", "echo x");
    assert!(echo(&e).starts_with("syake-no-such-shell を起動できない"), "{}", echo(&e));
}

#[test]
fn m_bang_の標準エラーは別のバッファに出す() {
    let mut e = ed("abc\n");
    e.resize(1, 80, 40);
    keys(&mut e, "M->");
    shell(&mut e, "C-u M-!", "echo out&& echo oops 1>&2");
    assert_eq!(text(&e), "abc\nout\n", "C-u M-! で標準エラーは混ざらない");
    let err = e.buffer_by_name("*Shell Command Errors*").unwrap();
    assert_eq!(e.bufs[&err].buf.text().trim_end(), "oops");
    assert!(e.views[&1].shows(err), "標準エラーをほかのウィンドウに出す");
    assert_eq!(echo(&e), "（シェルのコマンドは標準エラーに 1 行出た（*Shell Command Errors*））");
    // 出力も 2 行以上なら、出力のウィンドウを分けて、その下に出す
    keys(&mut e, "C-x 1");
    shell(&mut e, "M-!", "echo a&& echo b&& echo bad 1>&2");
    let out = e.buffer_by_name(shell::OUTPUT).unwrap();
    assert!(e.views[&1].shows(out) && e.views[&1].shows(err));
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 3);
    assert_eq!(e.cur(1).name, "t", "選んでいるのは元のウィンドウ");
    assert_eq!(echo(&e), "出力は 2 行（*Shell Command Output*）（標準エラーに 1 行出た（*Shell Command Errors*））");
    keys(&mut e, "C-x 1");
    // 空なら混ぜる
    e.global.shell_error_buffer.clear();
    shell(&mut e, "M-!", "echo bad 1>&2");
    assert_eq!(echo(&e).trim_end(), "bad");
}

#[test]
fn c_u_m_bang_はポイントに入れ_c_u_m_bar_はリージョンを置き換える() {
    let mut e = ed("b\nc\na\n");
    keys(&mut e, "M->");
    shell(&mut e, "C-u M-!", "echo hi");
    assert_eq!(text(&e), "b\nc\na\nhi\n");
    // ポイントは入れた所の先頭、マークは末尾
    assert_eq!((e.point(1), e.mark(1)), (6, Some(9)));
    // リージョンを標準入力に渡す
    keys(&mut e, "M-< C-SPC C-n C-n C-n");
    shell(&mut e, "M-|", "sort");
    assert_eq!(echo(&e), "出力は 3 行（*Shell Command Output*）");
    let out = e.buffer_by_name(shell::OUTPUT).unwrap();
    assert_eq!(e.bufs[&out].buf.text(), "a\nb\nc\n");
    assert_eq!(text(&e), "b\nc\na\nhi\n", "C-u が無ければ変えない");
    // C-u ならリージョンを置き換え、1 回の undo で戻る
    keys(&mut e, "C-x 1 M-< C-SPC C-n C-n C-n");
    shell(&mut e, "C-u M-|", "sort");
    assert_eq!(text(&e), "a\nb\nc\nhi\n");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "b\nc\na\nhi\n");
    // マークが無ければ M-| は使えない。読み取り専用なら C-u M-! は使えない
    let mut e = ed("x\n");
    keys(&mut e, "M-|");
    assert_eq!(echo(&e), "マークが無い");
    e.cur_mut(1).read_only = true;
    keys(&mut e, "C-u M-!");
    assert_eq!(echo(&e), "t は読み取り専用");
    assert!(e.views[&1].mini.is_none());
}

#[test]
fn シェルのコマンドは_c_g_で止め_m_amp_は出力を足していく() {
    let mut e = ed("abc\n");
    let sleep = if cfg!(windows) { "ping -n 30 127.0.0.1 > nul" } else { "sleep 30" };
    keys(&mut e, "M-!");
    typing(&mut e, 1, &format!("{sleep}\n"));
    assert!(echo(&e).starts_with("実行中: "));
    // 待っている間にもう 1 つは動かせない
    keys(&mut e, "M-!");
    typing(&mut e, 1, "echo x\n");
    assert_eq!(echo(&e), "ほかのシェルのコマンドを実行中（C-g で止める）");
    let t = std::time::Instant::now();
    e.keyboard_quit(1);
    assert_eq!(echo(&e), "シェルのコマンドを止めた");
    e.shell_wait();
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
    // M-&（M-! の末尾の & も）は、出力のバッファをほかのウィンドウに出して足していく
    shell(&mut e, "M-!", "echo one&& echo two &");
    let b = e.buffer_by_name(shell::ASYNC).unwrap();
    assert_eq!(e.bufs[&b].buf.text(), "one\ntwo\n");
    assert!(!e.bufs[&b].buf.is_modified());
    assert_eq!(echo(&e), "echo one&& echo two が終わった（終了コード 0）");
    assert!(e.views[&1].shows(b));
    // 動いていなければ、同じバッファを空にして使う。閉じると止める
    keys(&mut e, "M-&");
    typing(&mut e, 1, &format!("{sleep}\n"));
    assert_eq!(e.bufs[&b].buf.text(), "");
    e.keyboard_quit(1);
    assert_eq!(e.shell_runs.len(), 1, "C-g では止めない");
    e.kill_buffer_now(b);
    e.shell_wait();
}

#[test]
fn ウィンドウを上下に分け_ポイントはウィンドウごと() {
    let mut e = ed("one\ntwo\nthree\n");
    e.resize(1, 30, 12);
    keys(&mut e, "C-n C-x 2");
    // 上のウィンドウ（本文 5 行とモードライン）、下のウィンドウ（本文 4 行とモードライン）、エコー領域
    let s = screen_trim(&mut e);
    assert_eq!(s.len(), 12);
    assert_eq!(&s[..3], ["one", "two", "three"]);
    assert_eq!(&s[6..9], ["one", "two", "three"]);
    assert!(s[5].starts_with("-:---  t ") && s[10].starts_with("-:---  t "), "{s:?}");
    let (rows, cur) = e.render(1).unwrap();
    assert_eq!((rows[5][0].style, rows[10][0].style), (style::MODE_LINE, style::MODE_LINE_INACTIVE));
    assert_eq!(cur, (0, 1), "選んでいるのは上");
    // 下を選んで動かしても、上のポイントは変わらない
    keys(&mut e, "C-x o C-n C-e");
    assert_eq!(lc(&e), (2, 5));
    let (rows, cur) = e.render(1).unwrap();
    assert_eq!(cur, (5, 8));
    assert_eq!((rows[5][0].style, rows[10][0].style), (style::MODE_LINE_INACTIVE, style::MODE_LINE));
    keys(&mut e, "C-x o");
    assert_eq!(lc(&e), (1, 0));
    // 片方での編集は、もう片方にも出る。もう片方のポイントは編集に追従する
    keys(&mut e, "M-< x");
    assert_eq!(screen_trim(&mut e)[6], "xone");
    keys(&mut e, "C-x o");
    assert_eq!(lc(&e), (2, 5));
    // C-u -1 C-x o は前へ。2 つなら同じ
    keys(&mut e, "C-x 2");
    let s = screen_trim(&mut e);
    // 下のウィンドウを分けた（上は 3 行、下は 2 行）
    assert!([5, 8, 10].iter().all(|&i| s[i].starts_with("-:---  t ")), "{s:?}");
    assert_eq!(e.views[&1].wins.layout.leaves(), [0, 1, 2]);
    assert_eq!(e.views[&1].wins.sel, 1);
    keys(&mut e, "C-u - 1 C-x o");
    assert_eq!(e.views[&1].wins.sel, 0);
    keys(&mut e, "C-u 2 C-x o");
    assert_eq!(e.views[&1].wins.sel, 2);
    // C-x 0 は選んでいるウィンドウを消し、場所を引き継いだウィンドウを選ぶ
    keys(&mut e, "C-x 0");
    assert_eq!(e.views[&1].wins.layout.leaves(), [0, 1]);
    assert_eq!(e.views[&1].wins.sel, 1);
    assert_eq!(lc(&e), (2, 5));
    // C-x 1 はほかをすべて消す
    keys(&mut e, "C-x 1");
    assert_eq!(e.views[&1].wins.layout.leaves(), [1]);
    assert_eq!(screen_trim(&mut e).iter().filter(|l| l.starts_with("-:")).count(), 1);
    keys(&mut e, "C-x 0");
    assert_eq!(echo(&e), "ウィンドウが 1 つだけなので消せない");
    keys(&mut e, "C-x o");
    assert_eq!(echo(&e), "ほかのウィンドウが無い");
}

#[test]
fn ウィンドウを左右に分け_別のバッファを表示する() {
    let mut e = ed("left side text\n");
    e.resize(1, 41, 6);
    keys(&mut e, "C-x 3 C-x o C-x b");
    typing(&mut e, 1, "*scratch*\n");
    // 左は 20 桁、区切りの線、右は 20 桁
    let s = screen(&mut e);
    assert!(s[0].starts_with(&format!("{:<20}|", "left side text")), "{s:?}");
    assert!(s[4].starts_with("-:---  t ") && s[4][21..].starts_with("-:---  *scratch*"), "{s:?}");
    let (rows, cur) = e.render(1).unwrap();
    assert_eq!(cur.0, 21, "カーソルは右のウィンドウ");
    assert!(rows[0].iter().any(|s| s.text == "|" && s.style == style::MODE_LINE_INACTIVE));
    // 狭いと分けられない
    e.resize(1, 30, 6);
    keys(&mut e, "C-x 3");
    assert_eq!(echo(&e), "ウィンドウが小さすぎて分けられない");
    // 選んでいない左のウィンドウが表示しているバッファを閉じると、左も別のバッファにする
    let t = e.buffer_by_name("t").unwrap();
    e.kill_buffer_now(t);
    assert_eq!(e.cur(1).name, "*scratch*");
    keys(&mut e, "C-x o");
    assert_eq!(e.cur(1).name, "*scratch*");
    let s = screen(&mut e);
    // 30 桁の端末では、左は 14 桁、右は 15 桁
    assert!(s[4].starts_with("-:---  *scratc|-:---  *scratch"), "{s:?}");
}

#[test]
fn ウィンドウの大きさを変え_そろえる() {
    let mut e = ed("one\ntwo\n");
    e.resize(1, 30, 12);
    keys(&mut e, "C-x ^");
    assert_eq!(echo(&e), "上下に分けていない");
    keys(&mut e, "C-x 2");
    let modelines = |e: &mut Editor| -> Vec<usize> {
        screen(e).iter().enumerate().filter(|(_, l)| l.starts_with("-:")).map(|(i, _)| i).collect()
    };
    assert_eq!(modelines(&mut e), [5, 10]);
    keys(&mut e, "C-u 2 C-x ^");
    assert_eq!(modelines(&mut e), [7, 10], "上が 2 行高くなる");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "shrink-window\n");
    assert_eq!(modelines(&mut e), [6, 10]);
    // 下を選んで高くすると、上が低くなる
    keys(&mut e, "C-x o C-u 3 C-x ^");
    assert_eq!(modelines(&mut e), [3, 10]);
    // どちらも本文の 1 行とモードラインは残す
    keys(&mut e, "C-u 2 0 C-x ^");
    assert_eq!(modelines(&mut e), [1, 10]);
    keys(&mut e, "C-x ^");
    assert_eq!(echo(&e), "これ以上は変えられない");
    keys(&mut e, "C-x +");
    assert_eq!(modelines(&mut e), [5, 10]);
    // 左右
    let mut e = ed("x\n");
    e.resize(1, 41, 6);
    keys(&mut e, "C-x 3 C-u 4 C-x }");
    let s = screen(&mut e);
    assert_eq!(s[0].find('|'), Some(24), "{s:?}");
    keys(&mut e, "C-u 6 C-x {");
    assert_eq!(screen(&mut e)[0].find('|'), Some(18));
}

fn click(e: &mut Editor, kind: syake_protocol::msg::MouseKind, x: u16, y: u16) {
    press(e, kind, 0, (x, y), "");
}

/// ボタン `button` の操作。`mods` は `C`、`M`、`CM`
fn press(e: &mut Editor, kind: syake_protocol::msg::MouseKind, button: u8, (x, y): (u16, u16), mods: &str) {
    let (ctrl, alt) = (mods.contains('C'), mods.contains('M'));
    e.mouse(1, 0, &syake_protocol::msg::MouseEv { kind, button, x, y, ctrl, alt });
}

/// `n` 回続けて押す（押したままにする）
fn clicks(e: &mut Editor, n: usize, x: u16, y: u16) {
    e.views.get_mut(&1).unwrap().clicks = None;
    for i in 0..n {
        click(e, syake_protocol::msg::MouseKind::Down, x, y);
        if i + 1 < n {
            click(e, syake_protocol::msg::MouseKind::Up, x, y);
        }
    }
}

#[test]
fn マウスでポイントを置き_リージョンを作り_ウィンドウを選ぶ() {
    use syake_protocol::msg::MouseKind::*;
    let mut e = ed("abc\ndef\nghi\n");
    e.resize(1, 30, 12);
    keys(&mut e, "C-x 2");
    let top = e.views[&1].wins.sel;
    assert!(e.mouse_update(1) == Some(true) && e.mouse_update(1).is_none(), "最初の 1 度だけ送る");
    // 下のウィンドウ（6 行目から）の 2 行目の 2 桁目を押す: 下を選び、そこにポイント
    click(&mut e, Down, 2, 7);
    click(&mut e, Up, 2, 7);
    assert_ne!(e.views[&1].wins.sel, top);
    assert_eq!(lc(&e), (1, 2));
    assert!(e.mark(1).is_none() || !e.cur(1).mark_active);
    // 行の末尾より右なら行の末尾、本文より下ならバッファの末尾
    click(&mut e, Down, 20, 6);
    assert_eq!(lc(&e), (0, 3));
    click(&mut e, Down, 0, 9);
    assert_eq!(e.point(1), 12);
    // ドラッグでリージョン
    click(&mut e, Down, 1, 6);
    click(&mut e, Drag, 2, 7);
    click(&mut e, Up, 2, 7);
    assert!(e.cur(1).mark_active);
    assert_eq!((e.mark(1), e.point(1)), (Some(1), 6));
    // 押すだけでリージョンを解く
    click(&mut e, Down, 0, 6);
    assert!(!e.cur(1).mark_active);
    // 上のモードライン（5 行目）を押して離すと、上を選ぶ
    click(&mut e, Down, 3, 5);
    click(&mut e, Up, 3, 5);
    assert_eq!(e.views[&1].wins.sel, top);
    // 上のモードラインをドラッグして、上を低くする
    let modelines = |e: &mut Editor| -> Vec<usize> {
        screen(e).iter().enumerate().filter(|(_, l)| l.starts_with("-:")).map(|(i, _)| i).collect()
    };
    assert_eq!(modelines(&mut e), [5, 10]);
    click(&mut e, Down, 3, 5);
    click(&mut e, Drag, 3, 3);
    click(&mut e, Up, 3, 3);
    assert_eq!(modelines(&mut e), [3, 10]);
    assert_eq!(e.views[&1].wins.sel, top, "動かしたら選ぶウィンドウは変えない");
    // 本文とモードラインの 1 行ずつは残す
    click(&mut e, Down, 3, 3);
    click(&mut e, Drag, 3, 0);
    assert_eq!(modelines(&mut e), [1, 10]);
    click(&mut e, Drag, 3, 20);
    assert_eq!(modelines(&mut e), [8, 10]);
    click(&mut e, Up, 3, 20);
    // ホイール: マウスの下のウィンドウをスクロールする（選ぶウィンドウは変えない）
    let b = e.views[&1].buf;
    let t = e.bufs.get_mut(&b).unwrap();
    let n = t.buf.len_bytes();
    t.buf.edit(n..n, &"x\n".repeat(30));
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Down), 3, 2);
    assert_eq!(e.views[&1].top.line, 3);
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Up), 3, 2);
    assert_eq!(e.views[&1].top.line, 0);
    // 左右の区切りの線をドラッグする
    let mut e = ed("x\n");
    e.resize(1, 41, 6);
    keys(&mut e, "C-x 3");
    assert_eq!(screen(&mut e)[0].find('|'), Some(20));
    click(&mut e, Down, 20, 1);
    click(&mut e, Drag, 26, 1);
    click(&mut e, Up, 26, 1);
    assert_eq!(screen(&mut e)[0].find('|'), Some(26));
    // 設定で使わなければ、何もしない
    e.views.get_mut(&1).unwrap().settings.mouse = false;
    click(&mut e, Down, 20, 1);
    click(&mut e, Drag, 10, 1);
    assert_eq!(screen(&mut e)[0].find('|'), Some(26));
    assert_eq!(e.mouse_update(1), Some(false));
}

#[test]
fn ほかのウィンドウで開く() {
    let d = Tmp::new("other-window");
    let f = d.path("other.txt");
    std::fs::write(&f, "other file\n").unwrap();
    let mut e = ed("main\n");
    e.resize(1, 40, 12);
    keys(&mut e, "C-x 4 f");
    assert!(echo_line(&mut e).contains("Find file in other window: "), "{}", echo_line(&mut e));
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{}\n", f.display()));
    e.resize(1, 40, 12);
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 2, "分けた");
    assert_eq!(e.cur(1).name, "other.txt", "ほかのウィンドウを選んで開く");
    assert_eq!(e.views[&1].wins.sel, 1);
    // C-x 4 b は、ウィンドウがあれば次のウィンドウで
    keys(&mut e, "C-x 4 b");
    typing(&mut e, 1, "*scratch*\n");
    assert_eq!(e.views[&1].wins.sel, 0);
    assert_eq!(e.cur(1).name, "*scratch*");
    // C-x 4 C-o は出すだけ（選ぶウィンドウは変えない）
    keys(&mut e, "C-x 4 C-o");
    typing(&mut e, 1, "t\n");
    assert_eq!(e.views[&1].wins.sel, 0);
    assert_eq!(e.cur(1).name, "*scratch*");
    assert!(screen_trim(&mut e)[6..].iter().any(|l| l.starts_with("main")), "{:?}", screen_trim(&mut e));
    // C-x 4 0 はバッファを閉じ、ウィンドウも消す
    keys(&mut e, "C-x 4 0");
    assert!(e.buffer_by_name("*scratch*").is_none() || e.cur(1).name != "*scratch*");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
    // 幅が 160 桁以上なら左右に分ける
    let mut e = ed("main\n");
    e.resize(1, 160, 12);
    keys(&mut e, "C-x 4 b");
    typing(&mut e, 1, "*scratch*\n");
    assert!(matches!(e.views[&1].wins.layout, window::Layout::Split { side: true, .. }));
}

#[test]
fn ビューごとに表示位置を持つ() {
    let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let mut e = ed(&body);
    view(&mut e, 2);
    keys(&mut e, "M->");
    // 遠くへ飛んだら、ポイントを中央にする（emacs と同じ）
    let (rows, cur) = e.render(1).unwrap();
    assert_eq!(rows[1][0].text, "line 99");
    assert!(rows[2].is_empty() && rows[3].is_empty());
    assert_eq!(cur, (0, 2));
    let (rows2, _) = e.render(2).unwrap();
    assert_eq!(rows2[0][0].text, "line 0");
}

#[test]
fn 長い行は折り返す() {
    let mut e = ed("0123456789abcdefghijklmnopqrstuvwxyz\nnext\n");
    let s = screen(&mut e);
    assert_eq!(s[0], "0123456789abcdefghi\\");
    assert_eq!(s[1], "jklmnopqrstuvwxyz");
    assert_eq!(s[2], "next");
    keys(&mut e, "C-e");
    assert_eq!(e.render(1).unwrap().1, (17, 1));
    // 折り返した行の中でスクロールする
    let long = "x".repeat(19 * 10);
    let mut e = ed(&long);
    keys(&mut e, "C-e");
    let (_, cur) = e.render(1).unwrap();
    assert_eq!(cur, (19, 2), "遠くへ動いたので中央にする");
    assert_eq!(e.top(1), render::Top { line: 0, row: 7 });
    keys(&mut e, "C-a");
    e.render(1);
    assert_eq!(e.top(1), render::Top::default());
}

#[test]
fn スクロールと_recenter() {
    let body: String = (0..100).map(|i| format!("{i}\n")).collect();
    let mut e = ed(&body);
    keys(&mut e, "C-v");
    assert_eq!(e.top(1).line, 2, "4 行の画面なら 2 行ずつ（2 行を残す）");
    assert_eq!(lc(&e).0, 2, "ポイントは画面の中に入れる");
    keys(&mut e, "M-v");
    assert_eq!(e.top(1).line, 0);
    keys(&mut e, "M-v");
    assert_eq!(echo(&e), "バッファの先頭");
    keys(&mut e, "M-5 M-0 C-n C-l");
    assert_eq!((lc(&e).0, e.top(1).line), (52, 50), "中央");
    keys(&mut e, "C-l");
    assert_eq!(e.top(1).line, 52, "上");
    keys(&mut e, "C-l");
    assert_eq!(e.top(1).line, 49, "下");
    // 遠くへ飛んだら中央にする
    keys(&mut e, "M-<");
    keys(&mut e, "M-8 M-0 C-n");
    e.render(1);
    assert_eq!(e.top(1).line, 78);
}

/// emacs 31.1（-Q -nw）で測ったものと比べる: 100 行、本文 13 行のウィンドウ
#[test]
fn ページめくりは_emacs_と同じ所で止まる() {
    let body: String = (1..=100).map(|i| format!("{i}\n")).collect();
    let open = |context, error_top_bottom| {
        let mut e = ed(&body);
        e.resize(1, 80, 15);
        e.render(1);
        assert_eq!(e.views[&1].text_rows(), 13);
        let s = &mut e.views.get_mut(&1).unwrap().settings;
        (s.next_screen_context_lines, s.scroll_error_top_bottom) = (context, error_top_bottom);
        e
    };
    // (先頭の行, ポイントの行)。1 から数える
    let press = |e: &mut Editor, k: &str, n: usize| -> Vec<(usize, usize)> {
        (0..n)
            .map(|_| {
                keys(e, k);
                e.render(1);
                (e.top(1).line + 1, lc(e).0 + 1)
            })
            .collect()
    };
    let d = crate::config::Settings::default();
    assert_eq!((d.next_screen_context_lines, d.scroll_error_top_bottom), (2, false), "既定は emacs と同じ");

    // 既定: 動かせなければ、そのまま知らせる
    let mut e = open(2, false);
    assert_eq!(press(&mut e, "C-v", 9).last(), Some(&(100, 100)));
    assert_eq!(press(&mut e, "C-v", 1), [(100, 100)]);
    assert_eq!(echo(&e), "バッファの末尾");
    assert_eq!(press(&mut e, "M-v", 2), [(89, 100), (78, 90)]);
    let mut e = open(1, false);
    assert_eq!(press(&mut e, "C-v", 9)[6..], [(85, 85), (97, 97), (97, 97)], "最後の 4 行を残す");
    assert_eq!(echo(&e), "バッファの末尾");

    // 端で、ポイントを末尾と先頭へ
    let mut e = open(1, true);
    assert_eq!(press(&mut e, "C-v", 9)[7..], [(97, 97), (97, 101)]);
    assert_eq!(press(&mut e, "C-v", 1), [(97, 101)]);
    assert_eq!(echo(&e), "バッファの末尾");
    assert_eq!(press(&mut e, "M-v", 8).last().unwrap().0, 1);
    assert_eq!(press(&mut e, "M-v", 1), [(1, 1)]);
    assert_eq!(press(&mut e, "M-v", 1), [(1, 1)]);
    assert_eq!(echo(&e), "バッファの先頭");

    // 数引数
    let mut e = open(2, false);
    assert_eq!(press(&mut e, "M-3 M-0 C-v", 4), [(31, 31), (61, 61), (91, 91), (91, 91)]);
    let mut e = open(2, true);
    assert_eq!(press(&mut e, "M-3 M-0 C-v", 4)[2..], [(91, 91), (91, 101)]);

    // 1 画面に収まるバッファは動かない
    let mut e = ed("a\nb\n");
    e.resize(1, 80, 15);
    assert_eq!(press(&mut e, "C-v", 1), [(1, 1)]);
}

#[test]
fn モードライン() {
    let mut e = ed("a\nb\n");
    let m = mode_line(&mut e);
    assert!(m.starts_with("-:---  t   All  L1 C0 "), "{m}");
    keys(&mut e, "C-n C-f");
    assert!(mode_line(&mut e).contains("L2 C1"));
}

// ---------------------------------------------------------------------------
// ファイル
// ---------------------------------------------------------------------------

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("syake-editor-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn save(e: &mut Editor) {
    keys(e, "C-x C-s");
}

fn open(e: &mut Editor, p: &Path) {
    e.find_file(1, p, false);
}

fn opened(t: &Tmp, name: &str, text: &str) -> (Editor, PathBuf) {
    let p = t.path(name);
    std::fs::write(&p, text).unwrap();
    let mut e = ed("");
    open(&mut e, &p);
    (e, p)
}

/// 括弧の自動補完（smartparens）を切って開く（字下げだけを試すテスト用）
fn opened_no_sp(t: &Tmp, name: &str, text: &str) -> (Editor, PathBuf) {
    let (mut e, p) = opened(t, name, text);
    set(&mut e, "editor.smartparens = false");
    (e, p)
}

// ---------------------------------------------------------------------------
// MCP（syake mcp の道具の中身）
// ---------------------------------------------------------------------------

/// MCP の答えを受け取る口と、すぐに返った答え（保存の承認を待っていれば None）
type McpTry = (std::sync::mpsc::Receiver<Result<String, String>>, Option<Result<serde_json::Value, String>>);

/// MCP の道具を呼ぶ
fn mcp_try(e: &mut Editor, tool: &str, args: serde_json::Value) -> McpTry {
    let (tx, rx) = std::sync::mpsc::channel();
    e.mcp_call(
        tool,
        &args.to_string(),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    let r = rx.try_recv().ok().map(|r| r.map(|t| serde_json::from_str(&t).unwrap_or(serde_json::Value::String(t))));
    (rx, r)
}

fn mcp(e: &mut Editor, tool: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
    mcp_try(e, tool, args).1.expect("すぐに答える")
}

/// プロジェクトのルートを `t` にして、a.txt と .env を置き、a.txt を開いた状態
fn mcp_ed(t: &Tmp) -> Editor {
    std::fs::write(t.path("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(t.path(".env"), "SECRET=1\n").unwrap();
    let mut e = ed("");
    e.project = Some(t.0.clone());
    e.default_dir = t.0.clone();
    open(&mut e, &t.path("a.txt"));
    e
}

#[test]
fn mcp_でエディタの状態とバッファを読む() {
    let t = Tmp::new("mcp-read");
    let mut e = mcp_ed(&t);
    keys(&mut e, "C-n C-SPC C-e");
    let s = mcp(&mut e, "get_editor_state", serde_json::json!({})).unwrap();
    let sel = &s["active_client"]["selected"];
    assert_eq!(sel["file"], "a.txt");
    assert_eq!(sel["cursor"], serde_json::json!({ "line": 2, "column": 4 }));
    assert_eq!(sel["selection"]["text"], "two");
    assert_eq!(sel["selection"]["start"], serde_json::json!({ "line": 2, "column": 1 }));
    assert_eq!(s["open_files"][0]["file"], "a.txt");
    assert_eq!(s["clients"], 1);
    // 保存していない変更も読める
    keys(&mut e, "C-g C-e x");
    let r = mcp(&mut e, "read_buffer", serde_json::json!({ "file": "a.txt", "start_line": 2 })).unwrap();
    assert_eq!(
        (r["text"].as_str(), r["modified"].as_bool(), r["total_lines"].as_u64()),
        (Some("twox\nthree\n"), Some(true), Some(4))
    );
    let r = mcp(&mut e, "read_buffer", serde_json::json!({ "file": t.path("a.txt"), "end_line": 1 })).unwrap();
    assert_eq!(r["text"], "one\n", "絶対パスでもよい");
    // 見せないもの: .env、ルートの外、開いていないファイル
    open(&mut e, &t.path(".env"));
    let s = mcp(&mut e, "get_editor_state", serde_json::json!({})).unwrap();
    assert_eq!(s["active_client"]["selected"]["file"], serde_json::Value::Null);
    assert_eq!(s["open_files"].as_array().unwrap().len(), 1, ".env は一覧に出さない");
    let err = mcp(&mut e, "read_buffer", serde_json::json!({ "file": ".env" })).unwrap_err();
    assert!(err.contains("見せないファイル"), "{err}");
    assert!(mcp(&mut e, "read_buffer", serde_json::json!({ "file": "../x.txt" })).is_err());
    assert!(mcp(&mut e, "read_buffer", serde_json::json!({ "file": "b.txt" })).unwrap_err().contains("開いていない"));
    assert!(
        mcp(&mut e, "get_diagnostics", serde_json::json!({})).unwrap()["diagnostics"].as_array().unwrap().is_empty()
    );
    assert!(mcp(&mut e, "no_such_tool", serde_json::json!({})).is_err());
    // プロジェクトが無ければ使えない
    e.project = None;
    assert!(mcp(&mut e, "get_editor_state", serde_json::json!({})).unwrap_err().contains("プロジェクトが無い"));
}

#[test]
fn mcp_でバッファを編集し_ファイルを開いて見せる() {
    let t = Tmp::new("mcp-edit");
    let mut e = mcp_ed(&t);
    let r = mcp(
        &mut e,
        "edit_buffer",
        serde_json::json!({ "file": "a.txt", "old_string": "two\n", "new_string": "2\n2b\n" }),
    )
    .unwrap();
    assert_eq!((r["replacements"].as_u64(), r["line"].as_u64()), (Some(1), Some(2)));
    assert_eq!(text(&e), "one\n2\n2b\nthree\n");
    assert_eq!(std::fs::read_to_string(t.path("a.txt")).unwrap(), "one\ntwo\nthree\n", "ディスクには書かない");
    assert!(echo(&e).starts_with("エージェント（MCP）が a.txt を変えた"));
    // 1 回の undo で戻る
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "one\ntwo\nthree\n");
    // 1 か所に決まらない、見つからない
    let err = mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "o", "new_string": "0" }))
        .unwrap_err();
    assert!(err.contains("2 か所"), "{err}");
    let r = mcp(
        &mut e,
        "edit_buffer",
        serde_json::json!({ "file": "a.txt", "old_string": "o", "new_string": "0", "replace_all": true }),
    )
    .unwrap();
    assert_eq!(r["replacements"], 2);
    assert_eq!(text(&e), "0ne\ntw0\nthree\n");
    assert!(
        mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "zzz", "new_string": "" }))
            .is_err()
    );
    // 開いていないファイルは開いて変える。無いファイルは old_string が空なら作る（どちらも表示はしない）
    std::fs::write(t.path("b.txt"), "bee\n").unwrap();
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "b.txt", "old_string": "bee", "new_string": "B" })).unwrap();
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "sub/new.txt", "old_string": "", "new_string": "new\n" }))
        .unwrap();
    let nb = e.buffer_of_path(&t.path("sub/new.txt")).unwrap();
    assert_eq!(e.bufs[&nb].buf.text(), "new\n");
    assert!(!t.path("sub/new.txt").exists());
    assert_eq!(e.cur(1).name, "a.txt");
    assert!(
        mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "none.txt", "old_string": "x", "new_string": "y" }))
            .is_err()
    );
    assert!(
        mcp(&mut e, "edit_buffer", serde_json::json!({ "file": ".env", "old_string": "", "new_string": "y" })).is_err()
    );
    // 開いて見せる
    let r = mcp(&mut e, "open_file", serde_json::json!({ "file": "b.txt", "line": 1, "column": 2 })).unwrap();
    assert_eq!(r["cursor"], serde_json::json!({ "line": 1, "column": 2 }));
    assert_eq!(e.cur(1).name, "b.txt");
    assert_eq!(text(&e), "B\n");
}

#[test]
fn mcp_の保存は差分を見せて尋ね_y_のときだけ保存する() {
    let t = Tmp::new("mcp-save");
    let mut e = mcp_ed(&t);
    e.resize(1, 60, 20);
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "two", "new_string": "2" })).unwrap();
    // y: 保存する
    let (rx, r) = mcp_try(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" }));
    assert!(r.is_none(), "答えるまで待つ");
    let m = e.views[&1].mini.as_ref().unwrap();
    assert_eq!(m.prompt, "エージェントが a.txt の保存を求めている。保存する？ (y / n) ");
    let s = screen_trim(&mut e);
    assert!(s.iter().any(|l| l.contains("*diff a.txt*")), "差分をほかのウィンドウに出す: {s:?}");
    assert!(s.iter().any(|l| l.starts_with("+2")), "変えた行が見える: {s:?}");
    assert_eq!(e.cur(1).name, "a.txt", "選んでいるウィンドウは変えない");
    typing(&mut e, 1, "y");
    assert!(rx.try_recv().unwrap().is_ok());
    assert_eq!(std::fs::read_to_string(t.path("a.txt")).unwrap(), "one\n2\nthree\n");
    // 変更が無ければ尋ねない
    assert!(mcp(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" })).unwrap_err().contains("変更は無い"));
    // n と C-g は断る
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "one", "new_string": "1" })).unwrap();
    let (rx, _) = mcp_try(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" }));
    typing(&mut e, 1, "n");
    assert!(rx.try_recv().unwrap().unwrap_err().contains("断った"));
    let (rx, _) = mcp_try(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" }));
    e.keyboard_quit(1);
    assert!(rx.try_recv().unwrap().unwrap_err().contains("断った"));
    assert_eq!(std::fs::read_to_string(t.path("a.txt")).unwrap(), "one\n2\nthree\n");
    // ミニバッファを使っている間は、終わってから尋ねる
    keys(&mut e, "C-x b");
    let (rx, _) = mcp_try(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" }));
    assert!(
        e.views[&1].mini.as_ref().unwrap().prompt.contains("Switch")
            || e.views[&1].mini.as_ref().unwrap().prompt.contains("バッファ")
    );
    e.keyboard_quit(1);
    e.mcp_tick();
    assert!(e.views[&1].mini.as_ref().unwrap().prompt.starts_with("エージェントが a.txt の保存"));
    typing(&mut e, 1, "y");
    assert!(rx.try_recv().unwrap().is_ok());
    assert_eq!(std::fs::read_to_string(t.path("a.txt")).unwrap(), "1\n2\nthree\n");
    // クライアントが無ければ承認を求められない
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "three", "new_string": "3" }))
        .unwrap();
    e.remove_view(1);
    assert!(
        mcp(&mut e, "save_buffer", serde_json::json!({ "file": "a.txt" })).unwrap_err().contains("クライアントが無い")
    );
}

#[test]
fn ミニバッファでファイルを開く() {
    let t = Tmp::new("find");
    std::fs::write(t.path("a.txt"), "hello\n").unwrap();
    let mut e = ed("");
    e.default_dir = t.0.clone();
    keys(&mut e, "C-x C-f");
    let m = e.views[&1].mini.as_ref().unwrap();
    assert_eq!(m.text, format!("{}/", super::files::path_text(&t.0, '/')), "既定のディレクトリを入れておく");
    typing(&mut e, 1, "a.txt");
    keys(&mut e, "RET");
    assert_eq!((e.cur(1).name.as_str(), text(&e)), ("a.txt", "hello\n".into()));
    // 同じファイルをもう一度開くと、そのバッファを表示する
    keys(&mut e, "C-x b RET");
    keys(&mut e, "C-x C-f");
    typing(&mut e, 1, "a.txt");
    keys(&mut e, "RET");
    assert_eq!(e.bufs.values().filter(|b| b.name.starts_with("a.txt")).count(), 1);
    assert_eq!(e.cur(1).name, "a.txt");
}

#[test]
fn shift_jis_と_crlf_のファイルを編集して元の形式で保存する() {
    let t = Tmp::new("sjis");
    let p = t.path("a.txt");
    let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("日本語の文章です。\r\n二行目\r\n");
    std::fs::write(&p, &bytes).unwrap();
    let mut e = ed("");
    open(&mut e, &p);
    assert_eq!(text(&e), "日本語の文章です。\n二行目\n");
    let m = mode_line(&mut e);
    assert!(m.contains("-:---  a.txt") && m.contains("Shift_JIS CRLF"), "{m}");
    typing(&mut e, 1, "追加");
    assert!(mode_line(&mut e).contains("-:**-  a.txt"));
    save(&mut e);
    assert!(echo(&e).contains("を保存した"), "{}", echo(&e));
    assert!(mode_line(&mut e).contains("-:---  a.txt"));
    let (want, _, _) = encoding_rs::SHIFT_JIS.encode("追加日本語の文章です。\r\n二行目\r\n");
    assert_eq!(std::fs::read(&p).unwrap(), want.into_owned());
    // Shift_JIS に無い文字は保存しない
    typing(&mut e, 1, "😀");
    save(&mut e);
    assert!(echo(&e).contains("「😀」（U+1F600、1 行目） は Shift_JIS に変換できない"), "{}", echo(&e));
    assert!(e.cur(1).buf.is_modified());
}

#[test]
fn 末尾の改行を加え_undo_できる() {
    let t = Tmp::new("eol");
    let (mut e, p) = opened(&t, "b.txt", "a\n");
    keys(&mut e, "M->");
    typing(&mut e, 1, "b");
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\nb\n");
    assert_eq!(text(&e), "a\nb\n", "バッファにも加える");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "a\nb", "加えた改行は 1 回の undo で戻る");
    // 元のファイルに末尾の改行が無ければ加えない
    let (mut e, q) = opened(&t, "c.txt", "x");
    typing(&mut e, 1, "y");
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&q).unwrap(), "yx");
}

#[test]
fn 新しいファイルと別の名前での保存() {
    let t = Tmp::new("new");
    let p = t.path("new.txt");
    let mut e = ed("");
    open(&mut e, &p);
    assert!(echo(&e).contains("新しいファイル"), "{}", echo(&e));
    typing(&mut e, 1, "hi");
    // 未保存の変更があっても、別のファイルを開ける
    open(&mut e, &t.path("other.txt"));
    assert_eq!(e.cur(1).name, "other.txt");
    keys(&mut e, "C-x b RET");
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "hi\n", "新しいファイルは末尾に改行を加える");
    // C-x C-w: すでにあるファイルなら尋ねる
    std::fs::write(t.path("w.txt"), "old\n").unwrap();
    keys(&mut e, "C-x C-w C-a C-k");
    typing(&mut e, 1, &t.path("w.txt").display().to_string());
    keys(&mut e, "RET");
    assert!(echo_line(&mut e).contains("はすでにある"));
    keys(&mut e, "y");
    assert_eq!(std::fs::read_to_string(t.path("w.txt")).unwrap(), "hi\n");
    assert_eq!(e.cur(1).name, "w.txt");
    assert_eq!(e.cur(1).file.as_ref().unwrap().path, t.path("w.txt"));
}

#[test]
fn ファイルの無いバッファの保存は名前を尋ねる() {
    let t = Tmp::new("noname");
    let mut e = ed("text");
    e.default_dir = t.0.clone();
    save(&mut e);
    assert_eq!(e.views[&1].mini.as_ref().unwrap().prompt, "Write file: ");
    typing(&mut e, 1, "~x");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, "saved.txt");
    keys(&mut e, "RET");
    assert_eq!(std::fs::read_to_string(t.path("saved.txt")).unwrap(), "text\n");
}

#[test]
fn 未保存のバッファを順に尋ねて保存する() {
    let t = Tmp::new("some");
    let (mut e, a) = opened(&t, "a.txt", "a\n");
    typing(&mut e, 1, "1");
    let b = t.path("b.txt");
    std::fs::write(&b, "b\n").unwrap();
    open(&mut e, &b);
    typing(&mut e, 1, "2");
    keys(&mut e, "C-x s");
    assert!(echo_line(&mut e).contains("a.txt を保存する？"));
    keys(&mut e, "n");
    assert!(echo_line(&mut e).contains("b.txt を保存する？"));
    keys(&mut e, "y");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "2b\n");
    assert!(e.views[&1].mini.is_none());
}

#[test]
fn 未保存のバッファを閉じるときは尋ねる() {
    let t = Tmp::new("kill");
    let (mut e, _) = opened(&t, "a.txt", "a\n");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x k RET");
    assert!(echo_line(&mut e).contains("未保存の変更がある"));
    keys(&mut e, "n");
    assert_eq!(e.cur(1).name, "a.txt");
    keys(&mut e, "C-x k RET y");
    assert!(e.buffer_by_name("a.txt").is_none());
}

#[test]
fn バイナリファイルは尋ねてから開く() {
    let t = Tmp::new("bin");
    let p = t.path("x.bin");
    std::fs::write(&p, b"\x00\x01ab\r").unwrap();
    let mut e = ed("");
    open(&mut e, &p);
    assert!(echo_line(&mut e).contains("バイナリファイルらしい"));
    keys(&mut e, "z");
    assert_eq!(echo(&e), "y か n で答えてください");
    keys(&mut e, "n");
    assert_eq!(e.cur(1).name, "t");
    open(&mut e, &p);
    keys(&mut e, "y");
    assert_eq!(e.cur(1).name, "x.bin");
    // 制御文字は ^@ のように見せる
    assert_eq!(screen(&mut e)[0], "^@^Aab^M");
}

#[test]
fn 外部で変わったら差分を編集として読み直し_ポイントは残る() {
    let t = Tmp::new("reload");
    let (mut e, p) = opened(&t, "a.txt", "one\ntwo\nthree\n");
    // ポイントは "three" の "h" の前
    keys(&mut e, "C-n C-n C-f");
    assert_eq!(e.check_files(), Recheck::No, "変わっていない");
    std::fs::write(&p, "ONE\nzero\ntwo\nthree\n").unwrap();
    e.check_files();
    assert_eq!(text(&e), "ONE\nzero\ntwo\nthree\n");
    assert!(echo(&e).contains("読み直した"), "{}", echo(&e));
    assert!(!e.cur(1).buf.is_modified());
    let p1 = e.point(1);
    assert_eq!(e.cur(1).buf.slice(p1..p1 + 1), "h", "変わっていない行のポイントはそのまま");
    // 読み直しは 1 回の undo で戻せる（戻すと未保存の変更になる）
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "one\ntwo\nthree\n");
    assert!(e.cur(1).buf.is_modified());
}

#[test]
fn 表示していないバッファも外部変更に追従する() {
    let t = Tmp::new("hidden");
    let (mut e, p) = opened(&t, "a.txt", "one\n");
    keys(&mut e, "C-x b RET");
    std::fs::write(&p, "two\n").unwrap();
    e.check_files();
    assert_eq!(e.bufs[&e.buffer_by_name("a.txt").unwrap()].buf.text(), "two\n");
    assert!(echo(&e).contains("a.txt が外部で変わったので読み直した"));
}

#[test]
fn 未保存の変更があれば_3_way_マージする() {
    let t = Tmp::new("merge");
    let (mut e, p) = opened(&t, "a.txt", "1\n2\n3\n4\n5\n");
    typing(&mut e, 1, "mine ");
    std::fs::write(&p, "1\n2\n3\n4\ntheirs\n").unwrap();
    e.check_files();
    assert_eq!(text(&e), "mine 1\n2\n3\n4\ntheirs\n");
    assert!(echo(&e).contains("マージした"), "{}", echo(&e));
    assert!(e.cur(1).buf.is_modified(), "自分の変更はまだ保存していない");
    // 保存するとき、ディスクは基準の内容と同じなので尋ねない
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine 1\n2\n3\n4\ntheirs\n");
    // 自分の保存は外部変更とみなさない
    e.check_files();
    assert!(echo(&e).contains("を保存した"), "{}", echo(&e));
}

#[test]
fn 衝突したらマージせず_保存の前に尋ねる() {
    let t = Tmp::new("conflict");
    let (mut e, p) = opened(&t, "a.txt", "1\n2\n3\n");
    typing(&mut e, 1, "mine");
    std::fs::write(&p, "theirs\n2\n3\n").unwrap();
    e.check_files();
    assert_eq!(text(&e), "mine1\n2\n3\n", "マージしない");
    assert!(echo(&e).contains("衝突している（1 か所、1 行目から）"), "{}", echo(&e));
    assert!(mode_line(&mut e).contains("[外部の変更と衝突]"));
    // 同じ内容では何度も知らせない
    e.views.get_mut(&1).unwrap().echo.clear();
    e.check_files();
    assert!(echo(&e).is_empty());
    // 保存しようとすると尋ねる。n ならやめる、y なら上書きする
    save(&mut e);
    assert!(echo_line(&mut e).contains("上書きして保存する？"));
    keys(&mut e, "n");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "theirs\n2\n3\n");
    save(&mut e);
    keys(&mut e, "y");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine1\n2\n3\n");
    assert!(!mode_line(&mut e).contains("衝突"));
}

#[test]
fn 衝突は印を入れてマージするか_バッファかディスクを選ぶ() {
    let t = Tmp::new("conflict-resolve");
    // 衝突していなければ知らせる
    let (mut e, p) = opened(&t, "a.txt", "1\n2\n3\n4\n5\n");
    mx(&mut e, "resolve-external-conflict");
    assert!(echo(&e).contains("衝突していない"), "{}", echo(&e));
    let conflict = |e: &mut Editor| {
        keys(e, "M-<");
        typing(e, 1, "mine");
        std::fs::write(&p, "theirs\n2\n3\n4\nfive\n").unwrap();
        e.check_files();
        assert!(echo(e).contains("M-x resolve-external-conflict で"), "{}", echo(e));
    };
    // merge: 印を入れ、ほかの変更はマージする。ポイントは最初の印へ
    conflict(&mut e);
    mx(&mut e, "resolve-external-conflict");
    assert!(echo_line(&mut e).contains("衝突をどうする？"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "merge");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "<<<<<<< バッファ\nmine1\n=======\ntheirs\n>>>>>>> ディスク\n2\n3\n4\nfive\n");
    assert_eq!(e.point(1), 0);
    assert!(echo(&e).contains("1 か所の衝突に印を入れた"), "{}", echo(&e));
    assert!(!mode_line(&mut e).contains("衝突"));
    // 直して保存すれば、尋ねずに書く（ディスクの内容が基準になった）
    keys(&mut e, "C-k C-k C-k C-k C-k C-k C-n C-k C-k");
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "theirs\n2\n3\n4\nfive\n");
    // keep: バッファのまま。保存すれば上書きする（尋ねない）
    std::fs::write(&p, "1\n2\n3\n4\n5\n").unwrap();
    e.check_files();
    conflict(&mut e);
    mx(&mut e, "resolve-external-conflict");
    typing(&mut e, 1, "keep");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "mine1\n2\n3\n4\n5\n");
    assert!(!mode_line(&mut e).contains("衝突"));
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine1\n2\n3\n4\n5\n");
    // disk: ディスクの内容にする
    std::fs::write(&p, "1\n2\n3\n4\n5\n").unwrap();
    e.check_files();
    conflict(&mut e);
    mx(&mut e, "resolve-external-conflict");
    typing(&mut e, 1, "disk");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "theirs\n2\n3\n4\nfive\n");
    assert!(!mode_line(&mut e).contains("衝突"));
    assert!(!mode_line(&mut e).contains("**"), "{}", mode_line(&mut e));
}

#[test]
fn 消えたら少し待ってから知らせ_保存すれば作り直す() {
    let t = Tmp::new("missing");
    let (mut e, p) = opened(&t, "a.txt", "x\n");
    std::fs::remove_file(&p).unwrap();
    assert_eq!(e.check_files(), Recheck::After(MISSING_GRACE));
    // 作り直されていれば、知らせない
    std::fs::write(&p, "x\n").unwrap();
    assert_eq!(e.check_files(), Recheck::No);
    assert!(!mode_line(&mut e).contains("消えた"));
    std::fs::remove_file(&p).unwrap();
    e.check_files();
    assert_eq!(e.check_files(), Recheck::No);
    assert!(mode_line(&mut e).contains("[ディスクから消えた]"));
    assert_eq!(text(&e), "x\n", "バッファは残す");
    save(&mut e);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "x\n");
    assert!(!mode_line(&mut e).contains("消えた"));
}

// ---------------------------------------------------------------------------
// 自動保存（§5-14）
// ---------------------------------------------------------------------------

/// 自動保存をその場で書く設定で、ファイルを開く
fn with_autosave(t: &Tmp, name: &str, text: &str) -> (Editor, PathBuf, PathBuf) {
    let dir = t.path("autosave");
    std::fs::create_dir_all(&dir).unwrap();
    let p = t.path(name);
    std::fs::write(&p, text).unwrap();
    let mut e = ed("");
    e.autosave = Some(crate::autosave::AutoSave::sync(dir.clone()));
    open(&mut e, &p);
    (e, p, dir)
}

fn autosaved(e: &Editor, p: &Path) -> Option<String> {
    e.autosave.as_ref().unwrap().read(p).map(|r| r.text)
}

#[test]
fn 編集が止まってから自動保存し_保存したら消す() {
    let t = Tmp::new("as-idle");
    let (mut e, p, _) = with_autosave(&t, "a.txt", "abc\n");
    let t0 = std::time::Instant::now();
    assert_eq!(e.autosave_tick(t0), None, "未保存の変更が無ければ何もしない");
    typing(&mut e, 1, "x");
    assert_eq!(e.autosave_tick(t0), Some(t0 + crate::autosave::IDLE));
    assert_eq!(autosaved(&e, &p), None, "まだ書かない");
    typing(&mut e, 1, "y");
    let t1 = t0 + std::time::Duration::from_secs(1);
    assert_eq!(e.autosave_tick(t1), Some(t1 + crate::autosave::IDLE), "編集が続けば延ばす");
    assert_eq!(e.autosave_tick(t1 + crate::autosave::IDLE), None);
    assert_eq!(autosaved(&e, &p).as_deref(), Some("xyabc\n"));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "abc\n", "元のファイルは変えない");
    save(&mut e);
    e.autosave_tick(t1 + crate::autosave::IDLE * 2);
    assert_eq!(autosaved(&e, &p), None, "保存したら消す");
}

#[test]
fn 編集を続けても一定の回数で自動保存する() {
    let t = Tmp::new("as-edits");
    let (mut e, p, _) = with_autosave(&t, "a.txt", "");
    let t0 = std::time::Instant::now();
    for i in 0..crate::autosave::EDITS {
        typing(&mut e, 1, "a");
        e.autosave_tick(t0 + std::time::Duration::from_millis(i));
    }
    assert_eq!(autosaved(&e, &p).map(|s| s.len()), Some(crate::autosave::EDITS as usize));
}

#[test]
fn 変更を戻したり閉じたりしたら自動保存を消す() {
    let t = Tmp::new("as-undo");
    let (mut e, p, _) = with_autosave(&t, "a.txt", "abc\n");
    let t0 = std::time::Instant::now();
    typing(&mut e, 1, "x");
    e.autosave_tick(t0);
    e.autosave_tick(t0 + crate::autosave::IDLE);
    assert!(autosaved(&e, &p).is_some());
    keys(&mut e, "C-/");
    e.autosave_tick(t0 + crate::autosave::IDLE);
    assert_eq!(autosaved(&e, &p), None, "undo で未保存の変更が無くなった");
    typing(&mut e, 1, "z");
    assert_eq!(e.autosave_all(), 1, "止めるときは待たずに書く");
    assert_eq!(autosaved(&e, &p).as_deref(), Some("zabc\n"));
    assert_eq!(e.autosave_all(), 0, "書いた版は書き直さない");
    keys(&mut e, "C-x k RET y");
    assert_eq!(autosaved(&e, &p), None, "変更を捨てて閉じた");
}

#[test]
fn 開いたときに自動保存から復元するか尋ねる() {
    let t = Tmp::new("as-recover");
    let (mut e, p, dir) = with_autosave(&t, "a.txt", "one\ntwo\n");
    keys(&mut e, "M->");
    typing(&mut e, 1, "three\n");
    e.autosave_all();
    // バックエンドが落ちた。新しいバックエンドで開く
    drop(e);
    let mut e = ed("");
    e.autosave = Some(crate::autosave::AutoSave::sync(dir.clone()));
    e.project = Some(t.0.clone());
    std::fs::create_dir_all(t.path(".git")).unwrap();
    e.add_view(2, term(100, 6));
    assert!(e.views[&2].echo.contains("自動保存が残っている: a.txt"), "{}", e.views[&2].echo);
    open(&mut e, &p);
    let l = echo_line(&mut e);
    assert!(l.contains("a.txt の自動保存が残っている（") && l.contains("秒前）。復元する？"), "{l}");
    keys(&mut e, "y");
    assert_eq!(text(&e), "one\ntwo\nthree\n");
    assert!(e.cur(1).buf.is_modified());
    assert!(echo(&e).contains("自動保存から復元した"));
    // 復元は 1 回の undo で戻せる
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "one\ntwo\n");
    keys(&mut e, "C-M-/");
    e.autosave_tick(std::time::Instant::now());
    // 保存すれば消える
    save(&mut e);
    e.autosave_tick(std::time::Instant::now());
    assert_eq!(autosaved(&e, &p), None);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\ntwo\nthree\n");
}

#[test]
fn 復元しなければ自動保存は残し_ファイルが変わっていれば知らせる() {
    let t = Tmp::new("as-decline");
    let (mut e, p, dir) = with_autosave(&t, "a.txt", "one\n");
    typing(&mut e, 1, "mine ");
    e.autosave_all();
    drop(e);
    std::fs::write(&p, "theirs\n").unwrap();
    let mut e = ed("");
    e.autosave = Some(crate::autosave::AutoSave::sync(dir.clone()));
    open(&mut e, &p);
    assert!(echo_line(&mut e).contains("その後にファイルが変わっている"));
    keys(&mut e, "n");
    assert_eq!(text(&e), "theirs\n");
    assert!(autosaved(&e, &p).is_some(), "残す");
    // 中身が同じ自動保存は、尋ねずに消す
    drop(e);
    let mut e = ed("");
    e.autosave = Some(crate::autosave::AutoSave::sync(dir));
    std::fs::write(&p, "mine one\n").unwrap();
    open(&mut e, &p);
    assert!(e.views[&1].mini.is_none());
    assert_eq!(autosaved(&e, &p), None);
}

#[test]
fn 別の名前で保存したら元の自動保存を消す() {
    let t = Tmp::new("as-write");
    let (mut e, p, _) = with_autosave(&t, "a.txt", "abc\n");
    typing(&mut e, 1, "x");
    e.autosave_all();
    assert!(autosaved(&e, &p).is_some());
    let q = t.path("b.txt");
    e.write_file(1, q.clone(), false);
    assert_eq!(autosaved(&e, &p), None);
    assert_eq!(autosaved(&e, &q), None, "保存したので、新しい名前でも残らない");
    assert_eq!(std::fs::read_to_string(&q).unwrap(), "xabc\n");
}

// ---------------------------------------------------------------------------
// completion（手順 8）
// ---------------------------------------------------------------------------

fn mini_text(e: &Editor) -> String {
    e.views[&1].mini.as_ref().map(|m| m.text.clone()).unwrap_or_default()
}

fn selected(e: &Editor) -> Option<String> {
    let c = e.views[&1].mini.as_ref()?.comp.as_ref()?;
    c.selected().map(|(t, _)| t)
}

#[test]
fn m_x_は候補から選ぶ() {
    let mut e = ed("abc def\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "word forw");
    assert_eq!(selected(&e).as_deref(), Some("forward-word"), "空白で区切った部分がどの順でも含まれれば一致");
    // 画面: プロンプトの前に番号と数、下に候補（キーと説明を薄く）
    e.resize(1, 100, 24);
    let s = screen(&mut e);
    assert_eq!(s.len(), 24);
    assert!(s[17].starts_with("-:---  t"), "高さの 1/4 まで（候補は 5 行）: {s:?}");
    assert!(s[18].starts_with("1/1    M-x word forw"), "{s:?}");
    assert!(s[19].starts_with("forward-word  M-f  単語の末尾へ進む"), "{s:?}");
    let (rows, cursor) = e.render(1).unwrap();
    assert_eq!(cursor, (20, 18), "カーソルはプロンプトの行");
    assert_eq!(rows[19][0].style, style::SELECTED_MATCH, "選んでいる候補の一致した文字");
    keys(&mut e, "RET");
    assert_eq!(lc(&e), (0, 3));
    // C-n / C-p で選び、TAB で入力に入れる
    keys(&mut e, "M-x");
    typing(&mut e, 1, "kill");
    let first = selected(&e).unwrap();
    keys(&mut e, "C-n");
    let second = selected(&e).unwrap();
    assert_ne!(first, second);
    keys(&mut e, "C-p C-p");
    assert_eq!(selected(&e), Some(first.clone()), "M-x では入力そのものは選べない");
    keys(&mut e, "TAB");
    assert_eq!(mini_text(&e), first);
    keys(&mut e, "C-g");
    // 含まれる候補が無ければ、文字の順で探す
    keys(&mut e, "M-x");
    typing(&mut e, 1, "eobuf");
    assert_eq!(selected(&e).as_deref(), Some("end-of-buffer"));
    keys(&mut e, "C-g");
    // 実行したコマンドを先頭に出す
    keys(&mut e, "M-x");
    assert_eq!(selected(&e).as_deref(), Some("forward-word"));
}

#[test]
fn バッファの候補は最近表示した順() {
    let mut e = ed("t\n");
    let a = e.create_buffer("aaa", Buffer::new());
    let b = e.create_buffer("bbb", Buffer::new());
    e.switch_to(1, a);
    e.switch_to(1, b);
    keys(&mut e, "C-x b");
    let c = e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap();
    let names: Vec<_> = (0..c.shown.len()).map(|i| c.cand(i).text.clone()).collect();
    assert_eq!(names, ["aaa", "t", "*scratch*", "bbb"], "既定（直前のバッファ）が先頭、いまのバッファが最後");
    // 候補に一致しても、C-p で入力そのものを選べば、その名前のバッファを作る
    typing(&mut e, 1, "aa");
    keys(&mut e, "C-p RET");
    assert_eq!(e.cur(1).name, "aa");
    // 閉じるバッファは候補から選ぶ
    keys(&mut e, "C-x k");
    assert_eq!(selected(&e).as_deref(), Some("aa"), "いまのバッファが先頭");
    typing(&mut e, 1, "zzz");
    keys(&mut e, "M-RET");
    assert!(echo_line(&mut e).contains("[一致する候補が無い]"));
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, "bb");
    keys(&mut e, "RET");
    assert!(e.buffer_by_name("bbb").is_none());
}

#[test]
fn ファイル名の候補とディレクトリの移動() {
    let t = Tmp::new("compfile");
    std::fs::create_dir_all(t.path("sub")).unwrap();
    std::fs::write(t.path("sub/inner.txt"), "inner\n").unwrap();
    std::fs::write(t.path("notes.txt"), "notes\n").unwrap();
    let mut e = ed("");
    e.default_dir = t.0.clone();
    // 見せるパスの区切りは、既定で / （Windows でも）
    let sep = '/';
    let root = format!("{}{sep}", super::files::path_text(&t.0, sep));
    keys(&mut e, "C-x C-f");
    assert_eq!(selected(&e), None, "ディレクトリまでなら入力そのものを選ぶ");
    typing(&mut e, 1, "su");
    keys(&mut e, "RET");
    assert_eq!(mini_text(&e), format!("{root}sub{sep}"), "ディレクトリを選ぶと、その中へ進む");
    keys(&mut e, "DEL");
    assert_eq!(mini_text(&e), root, "/ の直後の DEL で 1 つ上へ");
    typing(&mut e, 1, "sub/");
    keys(&mut e, "C-l");
    assert_eq!(mini_text(&e), root, "C-l も DEL と同じ");
    // 無い名前は、一致する候補があっても M-RET で入力そのもので開ける
    typing(&mut e, 1, "note");
    assert_eq!(selected(&e), Some(format!("{root}notes.txt")));
    keys(&mut e, "M-RET");
    assert_eq!(e.cur(1).name, "note");
    keys(&mut e, "C-x C-f");
    typing(&mut e, 1, "nt");
    assert_eq!(selected(&e), None, "ファイル名には flex を使わない");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{root}sub{sep}in"));
    keys(&mut e, "RET");
    assert_eq!(text(&e), "inner\n");
    // // で、その前を捨てる
    keys(&mut e, "C-x C-f");
    typing(&mut e, 1, "/");
    assert_eq!(mini_text(&e), "/");
    keys(&mut e, "C-g");
    // ~ を打った時点で、その前を捨てる
    keys(&mut e, "C-x C-f");
    typing(&mut e, 1, "~");
    assert_eq!(mini_text(&e), "~");
    typing(&mut e, 1, "/");
    assert_eq!(mini_text(&e), "~/");
    keys(&mut e, "C-g");
}

// ---------------------------------------------------------------------------
// 尋ねながら置き換える（M-%）
// ---------------------------------------------------------------------------

#[test]
fn m_パーセントで尋ねながら置き換え_1_回の_undo_で戻す() {
    let mut e = ed("foo x foo x Foo x FOO\n");
    keys(&mut e, "M-%");
    typing(&mut e, 1, "foo\nbar\n");
    assert_eq!(echo_line(&mut e), "foo を bar に置き換える？ (y / n / ! / . / q / ?)");
    assert_eq!(lc(&e), (0, 3), "ポイントは一致の末尾");
    typing(&mut e, 1, "y");
    assert_eq!(text(&e), "bar x foo x Foo x FOO\n");
    assert_eq!(lc(&e), (0, 9), "次の一致へ");
    typing(&mut e, 1, "n");
    // 残りをすべて。大文字と小文字は一致に合わせる
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), "bar x foo x Bar x BAR\n");
    assert!(e.views[&1].replace.is_none());
    assert_eq!(echo(&e), "3 個置き換えた");
    assert_eq!(e.mark(1), Some(0), "始めた位置にマーク");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "foo x foo x Foo x FOO\n", "1 回の undo で全部戻る");
    // 何も打たずに RET なら前回の組。. で置き換えて終える
    keys(&mut e, "M-<");
    keys(&mut e, "M-%");
    assert!(echo_line(&mut e).contains("既定は foo → bar"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "\n.");
    assert_eq!(text(&e), "bar x foo x Foo x FOO\n");
    assert_eq!(echo(&e), "1 個置き換えた");
}

#[test]
fn 置き換えはリージョンの中だけ_ほかのキーと_c_g_で終える() {
    let mut e = ed("a a a\na a\n");
    // 1 行目だけをリージョンにする
    keys(&mut e, "C-SPC C-e M-%");
    typing(&mut e, 1, "a\nb\n!");
    assert_eq!(text(&e), "b b b\na a\n");
    assert_eq!(echo(&e), "3 個置き換えた");
    // 大文字を打てば区別する。置き換えた後の文字列はそのまま
    let mut e = ed("A a A\n");
    keys(&mut e, "M-%");
    typing(&mut e, 1, "A\nx\n!");
    assert_eq!(text(&e), "x a x\n");
    // ほかのキーは置き換えを終え、そのキーを実行する
    let mut e = ed("ab ab\n");
    keys(&mut e, "M-%");
    typing(&mut e, 1, "ab\ncd\n");
    keys(&mut e, "C-e");
    assert!(e.views[&1].replace.is_none());
    assert_eq!(lc(&e), (0, 5));
    // C-g でも終える（置き換えたものは残す）
    keys(&mut e, "M-<");
    keys(&mut e, "M-%");
    typing(&mut e, 1, "\ny");
    keys(&mut e, "C-g");
    assert!(e.views[&1].replace.is_none());
    assert_eq!(text(&e), "cd ab\n");
    // 一致が無ければ、すぐに終える
    keys(&mut e, "M-%");
    typing(&mut e, 1, "zz\nyy\n");
    assert!(e.views[&1].replace.is_none());
    assert_eq!(echo(&e), "0 個置き換えた");
}

#[test]
fn 置き換えの文字列を打つたびに_一致と置き換えた後を見せる() {
    let src = "foo x Foo\nab foo\nfoo\n";
    let mut e = ed(src);
    let body = |e: &mut Editor| -> Vec<String> {
        e.resize(1, 60, 8);
        screen_trim(e)[..3].to_vec()
    };
    // 置き換える文字列: 一致に色を付け、数を出す
    keys(&mut e, "M-%");
    assert_eq!(styled(&mut e, style::LAZY), [""; 0]);
    typing(&mut e, 1, "fo");
    assert_eq!(styled(&mut e, style::LAZY), ["fo|Fo", "fo", "fo"]);
    assert_eq!(echo_line(&mut e), "置き換える文字列: fo  [4 か所]");
    typing(&mut e, 1, "o");
    assert_eq!(styled(&mut e, style::LAZY), ["foo|Foo", "foo", "foo"]);
    // 置き換えた後の文字列: 一致のすぐ後ろに見せる（大文字と小文字は一致に合わせる）。バッファは変えない
    typing(&mut e, 1, "\nb");
    assert_eq!(body(&mut e), ["foob x FooB", "ab foob", "foob"]);
    typing(&mut e, 1, "ar");
    assert_eq!(body(&mut e), ["foobar x FooBar", "ab foobar", "foobar"]);
    assert_eq!(styled(&mut e, style::ADDED_WORD), ["bar|Bar", "bar", "bar"]);
    keys(&mut e, "DEL");
    assert_eq!(body(&mut e), ["fooba x FooBa", "ab fooba", "fooba"]);
    assert_eq!(text(&e), src);
    // 決めたら、尋ねる一致の色だけにする
    keys(&mut e, "RET");
    assert_eq!(body(&mut e), ["foo x Foo", "ab foo", "foo"]);
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), "ba x Ba\nab ba\nba\n");
    // C-g でやめたら消す
    keys(&mut e, "C-/ M-< M-%");
    typing(&mut e, 1, "foo\nzz");
    assert_eq!(body(&mut e)[0], "foozz x FooZz");
    keys(&mut e, "C-g");
    assert_eq!(body(&mut e), ["foo x Foo", "ab foo", "foo"]);
    assert_eq!(styled(&mut e, style::LAZY), [""; 0]);
    // リージョンの中だけ。リージョンが無ければポイントから後ろだけ
    keys(&mut e, "M-< C-SPC C-e M-%");
    typing(&mut e, 1, "foo\nz");
    assert_eq!(body(&mut e), ["fooz x FooZ", "ab foo", "foo"]);
    keys(&mut e, "C-g M-< C-n C-n M-%");
    typing(&mut e, 1, "foo\nz");
    assert_eq!(body(&mut e), ["foo x Foo", "ab foo", "fooz"]);
}

#[test]
fn 正規表現の置き換えも打つたびに見せる() {
    let mut e = ed("f(1, 2) g(3, 4)\nx\n");
    let body = |e: &mut Editor| -> Vec<String> {
        e.resize(1, 80, 8);
        screen_trim(e)[..3].to_vec()
    };
    keys(&mut e, "C-M-%");
    // 書きかけなら理由を知らせる
    typing(&mut e, 1, "(\\w");
    assert!(echo_line(&mut e).contains("[正規表現が書きかけ: "), "{}", echo_line(&mut e));
    typing(&mut e, 1, ")\\((\\d), (\\d)\\)");
    assert!(echo_line(&mut e).ends_with("  [2 か所]"), "{}", echo_line(&mut e));
    // 括弧の中を使った、置き換えた後の文字列
    typing(&mut e, 1, "\n\\1[\\3 \\2]");
    assert_eq!(body(&mut e), ["f(1, 2)f[2 1] g(3, 4)g[4 3]", "x", ""]);
    // 長さ 0 の一致（行の先頭）。数は、実際に置き換える数と同じ
    keys(&mut e, "C-g C-M-%");
    typing(&mut e, 1, "^");
    assert!(echo_line(&mut e).ends_with("  [3 か所]"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "\n> ");
    assert_eq!(body(&mut e), ["> f(1, 2) g(3, 4)", "> x", ">"]);
    typing(&mut e, 1, "\n!");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("> f(1, 2) g(3, 4)\n> x\n> ", "3 個置き換えた"));
    // 挟んだ文字で折り返しの行が増えても、続きの行がずれない
    let mut e = ed("aaaaaaaaaa\nend\n");
    e.resize(1, 20, 8);
    keys(&mut e, "M-%");
    typing(&mut e, 1, "a\nbb");
    let s = screen_trim(&mut e);
    assert_eq!(&s[..3], ["abbabbabbabbabbabba\\", "bbabbabbabb", "end"], "{s:?}");
}

#[test]
fn 検索の途中の_m_パーセントは検索の文字列を置き換える() {
    let mut e = ed("foo bar foo\n");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "foo");
    keys(&mut e, "M-%");
    assert!(echo_line(&mut e).contains("foo を置き換える文字列"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "baz\n!");
    assert_eq!(text(&e), "baz bar baz\n", "いまの一致の先頭から置き換える");
}

#[test]
fn c_m_パーセントは正規表現で置き換える() {
    let mut e = ed("f(1, 2) g(3, 4)\n");
    keys(&mut e, "C-M-%");
    assert_eq!(echo_line(&mut e), "置き換える正規表現: ");
    typing(&mut e, 1, "(\\w)\\((\\d), (\\d)\\)\n\\1[\\3 \\2]\n");
    assert!(echo_line(&mut e).starts_with("正規表現"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), "f[2 1] g[4 3]\n");
    assert_eq!(echo(&e), "2 個置き換えた");
    // 長さ 0 の一致（行の先頭）も置き換え、止まらない
    let mut e = ed("a\nb\nc\n");
    keys(&mut e, "C-M-%");
    typing(&mut e, 1, "^\n> \n!");
    assert_eq!(text(&e), "> a\n> b\n> c\n> ");
    // 前回の組は、文字列と正規表現で分ける
    keys(&mut e, "M-%");
    assert_eq!(echo_line(&mut e), "置き換える文字列: ");
    keys(&mut e, "C-g C-M-%");
    assert!(echo_line(&mut e).contains("既定は ^ → > "), "{}", echo_line(&mut e));
    keys(&mut e, "C-g");
    // 誤った正規表現は始めない
    keys(&mut e, "C-M-%");
    typing(&mut e, 1, "(\n");
    assert!(echo(&e).starts_with("正規表現の誤り"), "{}", echo(&e));
}

#[test]
fn 正規表現のインクリメンタルサーチ() {
    let mut e = ed("foo1 bar22\nbaz333\n");
    keys(&mut e, "C-M-s");
    typing(&mut e, 1, "[0-9]+");
    assert_eq!(isearch_prompt(&mut e), "Regexp I-search: [0-9]+");
    assert_eq!(e.point(1), 4);
    keys(&mut e, "C-M-s");
    assert_eq!(e.point(1), 10, "C-M-s でも次へ");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 17);
    // 書きかけの正規表現はポイントを動かさずに知らせる
    keys(&mut e, "RET M-< C-M-s");
    typing(&mut e, 1, "(ba");
    assert!(isearch_prompt(&mut e).contains("[正規表現が書きかけ"), "{}", isearch_prompt(&mut e));
    assert_eq!(e.point(1), 0);
    typing(&mut e, 1, "r|baz)");
    assert_eq!(e.point(1), 8);
    // ^ は行の先頭
    keys(&mut e, "RET M-< C-M-s");
    typing(&mut e, 1, "^b");
    assert_eq!(e.point(1), 12);
    // M-r で文字列の検索に切り替える
    keys(&mut e, "RET M-< C-M-s");
    typing(&mut e, 1, "o.");
    assert_eq!(e.point(1), 3);
    keys(&mut e, "M-r");
    assert!(isearch_prompt(&mut e).starts_with("Failing I-search: o."), "{}", isearch_prompt(&mut e));
    keys(&mut e, "M-r");
    assert!(isearch_prompt(&mut e).starts_with("Regexp I-search: o."), "{}", isearch_prompt(&mut e));
    keys(&mut e, "C-g C-g");
    // 後ろ向き
    keys(&mut e, "M-> C-M-r");
    typing(&mut e, 1, "a.");
    assert_eq!(e.point(1), 12);
    keys(&mut e, "C-M-r");
    assert_eq!(e.point(1), 6);
    // 検索の中の M-% は正規表現で置き換える
    keys(&mut e, "M-%");
    typing(&mut e, 1, "<\\&>\n!");
    assert_eq!(text(&e), "foo1 b<ar>22\nb<az>333\n");
}

#[test]
fn m_q_で段落を詰め直す() {
    let mut e =
        ed("aaa bbb\nccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp qqq rrr sss ttt uuu vvv\n\nnext\n");
    keys(&mut e, "C-n C-f M-q");
    assert_eq!(
        text(&e),
        "aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp qqq\nrrr sss ttt uuu vvv\n\nnext\n",
        "70 桁に収める"
    );
    assert_eq!(e.point(1), 9, "ポイントは同じ文字の前（ccc の 2 文字目）");
    keys(&mut e, "C-/");
    assert_eq!(e.cur(1).buf.line_count(), 5, "1 回の undo で戻る");
    // 幅は設定で。2 行目の頭を付ける
    let mut e = ed("> one two three four five six\n> seven\n");
    set(&mut e, "editor.fill_column = 14");
    keys(&mut e, "M-q");
    assert_eq!(text(&e), "> one two\n> three four\n> five six\n> seven\n");
    // 変わらなければバッファを変えない
    let before = e.cur(1).buf.version();
    keys(&mut e, "M-q");
    assert_eq!(e.cur(1).buf.version(), before);
    // 箇条書きは項目ごと。続きの行は印と同じ幅の空白で
    let mut e = ed("- alpha beta gamma delta\n- one\n");
    set(&mut e, "editor.fill_column = 12");
    keys(&mut e, "M-q");
    assert_eq!(text(&e), "- alpha beta\n  gamma\n  delta\n- one\n");
    // 日本語は文字の間で折り返す（全角は 2 桁）
    let mut e = ed("これは日本語の文章です。\n続きの行。\n");
    set(&mut e, "editor.fill_column = 10");
    keys(&mut e, "M-q");
    assert_eq!(text(&e), "これは日本\n語の文章で\nす。続きの\n行。\n");
}

#[test]
fn m_q_はプログラムではコメントだけを詰め直し_リージョンの段落をすべて詰め直す() {
    let mut e = ed("fn main() {\n    // aaa bbb\n    // ccc\n    let x = 1;\n}\n");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.rs"));
    keys(&mut e, "M-q");
    assert!(echo(&e).contains("コメントだけ"), "{}", echo(&e));
    keys(&mut e, "C-n M-q");
    assert_eq!(text(&e), "fn main() {\n    // aaa bbb ccc\n    let x = 1;\n}\n");
    // リージョンの中の段落をすべて
    let mut e = ed("a\nb\n\nc\nd\n\ne\nf\n");
    keys(&mut e, "C-SPC C-n C-n C-n C-n M-q");
    assert_eq!(text(&e), "a b\n\nc d\n\ne\nf\n");
    assert!(!e.cur(1).mark_active);
}

#[test]
fn m_q_は_latex_と_asciidoc_の区切りの行をまたがない() {
    // LaTeX: 環境の始めと終わり、見出しの行は段落に入れない。`\item` は項目ごと。`%` のコメントも詰め直す
    let mut e = ed(
        "\\section{Intro}\none two\nthree\n\\begin{itemize}\n\\item alpha beta gamma delta\n\\item b\n\\end{itemize}\n% c1\n% c2\n",
    );
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.tex"));
    set(&mut e, "editor.fill_column = 18");
    keys(&mut e, "C-n M-q");
    assert_eq!(text(&e).lines().nth(1), Some("one two three"), "{}", text(&e));
    assert!(text(&e).starts_with("\\section{Intro}\none two three\n\\begin{itemize}\n"), "{}", text(&e));
    keys(&mut e, "C-n C-n M-q");
    assert!(text(&e).contains("\\item alpha beta\n      gamma delta\n\\item b\n"), "{}", text(&e));
    keys(&mut e, "M->");
    keys(&mut e, "C-p M-q");
    assert!(text(&e).ends_with("\\end{itemize}\n% c1 c2\n"), "{}", text(&e));
    // AsciiDoc: 見出し、属性、ブロックの区切りの行は段落に入れない
    let mut e = ed("== Title\n:toc: left\none\ntwo\n----\ncode\n----\n");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.adoc"));
    keys(&mut e, "C-n C-n M-q");
    assert_eq!(text(&e), "== Title\n:toc: left\none two\n----\ncode\n----\n");
    // Org: 見出し、予定、引き出し、`#+` の行は段落に入れない。コメント（`# `）はその中だけ
    let org = "* Head\nSCHEDULED: <2026-12-25 Fri>\n:ID: x\none\ntwo\n#+end_quote\n# c1\n# c2\n- a\n  b\n- c\n";
    let mut e = ed(org);
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.org"));
    keys(&mut e, "C-n C-n C-n M-q");
    keys(&mut e, "C-n C-n M-q C-n M-q");
    assert_eq!(text(&e), "* Head\nSCHEDULED: <2026-12-25 Fri>\n:ID: x\none two\n#+end_quote\n# c1 c2\n- a b\n- c\n");
    // 文章なので、RET で字下げせず、引用符を対にしない
    let mut e = ed("");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.org"));
    keys(&mut e, "( \" RET");
    assert_eq!(text(&e), "(\"\n)");
}

#[test]
fn 読み取り専用のバッファは置き換えない() {
    let mut e = ed("foo\n");
    let b = e.views[&1].buf;
    e.bufs.get_mut(&b).unwrap().read_only = true;
    keys(&mut e, "M-%");
    assert!(echo(&e).contains("読み取り専用"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// インクリメンタルサーチ（手順 8）
// ---------------------------------------------------------------------------

/// インクリメンタルサーチのプロンプト（先頭の一致の数 `1/3 ` は除く。数は別のテストで確かめる）
fn isearch_prompt(e: &mut Editor) -> String {
    let s = echo_line(e);
    match s.split_once(' ') {
        Some((n, rest)) if n.contains('/') && n.chars().all(|c| c.is_ascii_digit() || c == '/') => rest.to_string(),
        _ => s,
    }
}

#[test]
fn インクリメンタルサーチ() {
    let mut e = ed("foo bar\nFoo baz\nfoo\n");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "ba");
    assert_eq!(e.point(1), 6, "一致の末尾");
    assert_eq!(isearch_prompt(&mut e), "I-search: ba");
    typing(&mut e, 1, "z");
    assert_eq!(e.point(1), 15, "延ばすと、同じ位置から探し直す");
    keys(&mut e, "DEL");
    assert_eq!(e.point(1), 6, "DEL で 1 つ前の状態へ");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 14);
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 14, "見つからなければ動かない");
    assert_eq!(isearch_prompt(&mut e), "Failing I-search: ba");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 6, "もう一度押すと先頭から");
    assert_eq!(isearch_prompt(&mut e), "Wrapped I-search: ba");
    keys(&mut e, "RET");
    assert!(e.views[&1].isearch.is_none());
    assert_eq!(e.mark(1), Some(0), "始めた位置にマーク");
    // 大文字を打てば区別する
    keys(&mut e, "M-<");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "Foo");
    assert_eq!(e.point(1), 11);
    keys(&mut e, "C-g");
    assert_eq!(e.point(1), 0, "C-g で元の位置へ");
    assert!(e.views[&1].isearch.is_none());
    // 何も打たずに C-s を 2 回押すと、前回の文字列で探す
    keys(&mut e, "C-s C-s");
    assert_eq!(e.point(1), 6);
    // 見つからない部分を打って C-g を押すと、その部分を消す
    typing(&mut e, 1, "xx");
    assert_eq!(isearch_prompt(&mut e), "Failing I-search: baxx");
    let (rows, _) = e.render(1).unwrap();
    assert_eq!(rows[5].last().unwrap().style, style::FAIL);
    keys(&mut e, "C-g");
    assert_eq!(isearch_prompt(&mut e), "I-search: ba");
    // ほかのキーは検索を終え、そのキーを実行する
    keys(&mut e, "C-a");
    assert!(e.views[&1].isearch.is_none());
    assert_eq!(e.point(1), 0);
}

#[test]
fn 後ろ向きの検索と向きの切り替え() {
    let mut e = ed("abc abc abc\n");
    keys(&mut e, "C-e C-r");
    typing(&mut e, 1, "abc");
    assert_eq!(e.point(1), 8, "後ろ向きは一致の先頭");
    assert_eq!(isearch_prompt(&mut e), "I-search backward: abc");
    keys(&mut e, "C-r");
    assert_eq!(e.point(1), 4);
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 7, "向きを変えると、まず同じ一致の反対の端へ");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 11);
    // 前向きで見つからないまま C-r を押すと、いまの位置から後ろ向きに探す
    keys(&mut e, "RET C-e C-s");
    typing(&mut e, 1, "abc");
    assert_eq!(isearch_prompt(&mut e), "Failing I-search: abc");
    keys(&mut e, "C-r");
    assert_eq!(e.point(1), 8);
    assert_eq!(isearch_prompt(&mut e), "I-search backward: abc");
    keys(&mut e, "C-r");
    assert_eq!(e.point(1), 4);
    keys(&mut e, "DEL DEL");
    assert_eq!(isearch_prompt(&mut e), "Failing I-search: abc", "DEL で向きを変える前に戻る");
    // 後ろ向きで見つからないまま C-s を押すと、前向きに探す
    keys(&mut e, "RET M-< C-r");
    typing(&mut e, 1, "abc");
    assert_eq!(isearch_prompt(&mut e), "Failing I-search backward: abc");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 3);
    assert_eq!(isearch_prompt(&mut e), "I-search: abc");
    // C-w でポイントの後ろの単語を加える
    keys(&mut e, "RET M-< C-s");
    typing(&mut e, 1, "a");
    keys(&mut e, "C-w");
    assert_eq!(isearch_prompt(&mut e), "I-search: abc");
    keys(&mut e, "M-c");
    assert!(isearch_prompt(&mut e).contains("[大文字と小文字を区別する]"));
    keys(&mut e, "C-g");
}

#[test]
fn 見えている一致に色を付け_ほかのクライアントの編集に追従する() {
    let mut e = ed("ab ab ab\n");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "ab");
    let (rows, _) = e.render(1).unwrap();
    let styles: Vec<(String, u8)> = rows[0].iter().map(|s| (s.text.clone(), s.style)).collect();
    assert_eq!(
        styles,
        vec![
            ("ab".into(), style::MATCH),
            (" ".into(), style::TEXT),
            ("ab".into(), style::LAZY),
            (" ".into(), style::TEXT),
            ("ab".into(), style::LAZY),
        ]
    );
    // ほかのクライアントが先頭に入れても、一致の位置は動く
    view(&mut e, 2);
    typing(&mut e, 2, "xx");
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), 7, "次の一致（xxab ab| ab）");
    keys(&mut e, "DEL");
    assert_eq!(e.point(1), 4, "戻った状態の位置も動いている");
}

#[test]
fn 文字コードを指定して読み直す() {
    let t = Tmp::new("coding");
    let p = t.path("e.txt");
    let (bytes, _, _) = encoding_rs::EUC_JP.encode("日本語\r\n");
    std::fs::write(&p, &bytes).unwrap();
    let mut e = ed("");
    open(&mut e, &p);
    assert_eq!(text(&e), "日本語\n");
    keys(&mut e, "C-x RET r");
    typing(&mut e, 1, "windows-1252-unix");
    keys(&mut e, "RET");
    let latin = text(&e);
    assert_ne!(latin, "日本語\n");
    assert!(latin.ends_with("\r\n"), "-unix なら CR を残す");
    assert!(mode_line(&mut e).contains("windows-1252 LF"), "{}", mode_line(&mut e));
    assert!(!e.cur(1).buf.is_modified());
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "日本語\n", "undo できる");
    // 未保存の変更があれば尋ねる
    keys(&mut e, "C-x RET r");
    typing(&mut e, 1, "euc-jp");
    keys(&mut e, "RET");
    assert!(echo_line(&mut e).contains("未保存の変更を捨てて読み直す？"), "{}", echo_line(&mut e));
    keys(&mut e, "n");
    assert_eq!(text(&e), "日本語\n");
    keys(&mut e, "C-x RET r");
    typing(&mut e, 1, "euc-jp");
    keys(&mut e, "RET y");
    assert!(mode_line(&mut e).contains("EUC-JP CRLF"), "{}", mode_line(&mut e));
    assert!(!e.cur(1).buf.is_modified());
    // 名前の解釈
    assert_eq!(
        file::parse_coding("SJIS-unix"),
        Some(file::Coding {
            charset: file::Charset::Other(encoding_rs::SHIFT_JIS),
            bom: false,
            eol: Some(file::Eol::Lf)
        })
    );
    assert!(file::parse_coding("no-such").is_none());
}

// ---------------------------------------------------------------------------
// 設定（手順 9）
// ---------------------------------------------------------------------------

/// 知らせに出すパス（ホームの下なら ~ から。Windows の一時フォルダはホームの下にある）
fn home_short(e: &Editor, p: &Path) -> String {
    let home = std::env::home_dir().filter(|h| !h.as_os_str().is_empty());
    match home.and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => e.show_path(&Path::new("~").join(rest)),
        None => e.show_path(p),
    }
}

/// 設定を足す（バッファごとに決まる設定。`editor.fill_column = 14` の形）
fn set(e: &mut Editor, toml: &str) {
    e.config.add(toml);
    e.forget_all_local();
}

/// 設定のファイル `config.toml` を `text` にして読んだ状態
fn with_config(t: &Tmp, text: &str) -> (Editor, PathBuf) {
    let p = t.path("config.toml");
    std::fs::write(&p, text).unwrap();
    let mut e = ed("a\tb\n");
    e.set_config_paths(vec![p.clone()]);
    (e, p)
}

#[test]
fn 補完の小窓の色を設定で変え_変わったときだけ送る() {
    use syake_protocol::msg::{Palette, Rgb};
    let t = Tmp::new("cfg-colors");
    let (mut e, p) = with_config(&t, "");
    assert_eq!(e.palette_update(1), None, "既定のままなら送らない（クライアントは既定の色から始める）");
    std::fs::write(&p, "[colors]\npopup_bg = \"#112233\"\npopup_match_fg = \"9\"\n").unwrap();
    e.check_config();
    use syake_protocol::msg::style;
    let mut want = Palette::base();
    want.styles[style::POPUP as usize].bg = Some(Rgb::Rgb(0x11, 0x22, 0x33));
    want.styles[style::POPUP_MATCH as usize].fg = Some(Rgb::Index(9));
    want.styles[style::POPUP_SELECTED_MATCH as usize].fg = Some(Rgb::Index(9));
    want.derive();
    assert_eq!(want.styles[style::POPUP_ANNOT as usize].bg, Some(Rgb::Rgb(0x11, 0x22, 0x33)), "説明の背景も合わせる");
    assert_eq!(e.palette_update(1), Some(want));
    assert_eq!(e.palette_update(1), None, "送った後は、変わるまで送らない");
    // 色の書き方が違えばエラー（前の設定のまま）
    std::fs::write(&p, "[colors]\npopup_bg = \"blue\"\n").unwrap();
    e.check_config();
    assert!(echo(&e).contains("\"#rrggbb\" か、256 色の番号"), "{}", echo(&e));
    assert_eq!(e.palette_update(1), None);
    // 消せば既定に戻す
    std::fs::write(&p, "").unwrap();
    e.check_config();
    assert_eq!(e.palette_update(1), Some(Palette::default()));
}

#[test]
fn カラーテーマを選び_色を_1_つずつ変える() {
    use syake_protocol::msg::{Rgb, face};
    let t = Tmp::new("cfg-theme");
    let (mut e, p) = with_config(&t, "");
    assert_eq!(e.palette_update(1), None);
    std::fs::write(&p, "[colors]\ntheme = \"dark\"\nkeyword = \"#010203\"\n").unwrap();
    e.check_config();
    let got = e.palette_update(1).expect("変わった");
    use syake_protocol::msg::style;
    let mut dark = crate::theme::load("dark", None).unwrap();
    dark.derive();
    assert_eq!(got.faces[face::KEYWORD as usize].fg, Some(Rgb::Rgb(1, 2, 3)), "テーマの色を上書きする");
    assert_eq!(got.faces[face::STRING as usize], dark.faces[face::STRING as usize]);
    assert_eq!(got.styles[style::REGION as usize], dark.styles[style::REGION as usize]);
    assert_eq!(got.styles[style::POPUP as usize], dark.styles[style::POPUP as usize]);
    // 無いテーマは、知らせて default にする（知らせるのは 1 度だけ）
    std::fs::write(&p, "[colors]\ntheme = \"solarized\"\n").unwrap();
    e.check_config();
    assert_eq!(e.palette_update(1), Some(Palette::default()));
    assert!(echo(&e).contains("テーマ solarized は無い（あるのは default、dark、"), "{}", echo(&e));
    e.echo(1, String::new());
    e.views.get_mut(&1).unwrap().palette.faces[0].flags = 1;
    e.palette_update(1);
    assert_eq!(echo(&e), "");
    std::fs::write(&p, "[colors]\ntheme = \"../x\"\n").unwrap();
    e.check_config();
    assert!(echo(&e).contains("英数字と - と _ だけ"), "{}", echo(&e));
}

#[test]
fn テーマを選び_作り_保存するとすぐに変わる() {
    use syake_protocol::msg::{Rgb, face, style};
    let (mut e, t) = ext_ed("", "");
    std::fs::write(t.path("config.toml"), "").unwrap();
    e.set_config_paths(vec![t.path("config.toml")]);
    e.check_config();
    assert_eq!(e.palette_update(1), None);
    // M-x load-theme（この端末だけ。設定は変えない）
    mx(&mut e, "load-theme");
    typing(&mut e, 1, "nord\n");
    assert!(echo(&e).starts_with("テーマを nord にした"), "{}", echo(&e));
    let p = e.palette_update(1).expect("変わった");
    assert_eq!(p.styles[style::TEXT as usize].bg, Some(Rgb::Rgb(0x2e, 0x34, 0x40)));
    assert_eq!(eval(&mut e, "(current-theme)"), "nord");
    // M-x edit-theme で新しい名前: いまのテーマ（nord）を受け継ぐひな形
    mx(&mut e, "edit-theme");
    typing(&mut e, 1, "mine\n");
    assert_eq!(e.cur(1).name, "mine.toml", "{}", echo(&e));
    let tpl = text(&e);
    assert!(tpl.contains("inherits = \"nord\"\n") && tpl.contains("# keyword = \"#81a1c1\""), "{tpl}");
    let src = tpl.replace("# keyword = \"#81a1c1\"", "keyword = \"#010203\"");
    let len = e.cur(1).buf.len_bytes();
    e.cur_mut(1).buf.edit(0..len, &src);
    keys(&mut e, "C-x C-s");
    assert!(t.path("themes/mine.toml").is_file(), "{}", echo(&e));
    mx(&mut e, "load-theme");
    typing(&mut e, 1, "mine\n");
    let p = e.palette_update(1).expect("変わった");
    assert_eq!(p.faces[face::KEYWORD as usize].fg, Some(Rgb::Rgb(1, 2, 3)));
    assert_eq!(p.styles[style::TEXT as usize].bg, Some(Rgb::Rgb(0x2e, 0x34, 0x40)), "nord を受け継ぐ");
    // 保存すると、すぐに読み直す。書き誤りは知らせて default にする
    e.find_file(1, &t.path("themes/mine.toml"), false);
    let len = e.cur(1).buf.len_bytes();
    e.cur_mut(1).buf.edit(0..len, "[syntax]\nkeyword = \"blu\"\n");
    keys(&mut e, "C-x C-s");
    assert_eq!(e.palette_update(1), Some(syake_protocol::msg::Palette::default()));
    assert!(echo(&e).contains("テーマ mine") && echo(&e).contains("色 \"blu\" が分からない"), "{}", echo(&e));
    // 同梱の名前なら、そのテーマを受け継ぐ
    mx(&mut e, "edit-theme");
    typing(&mut e, 1, "dracula\n");
    assert!(text(&e).contains("inherits = \"dracula\"\n"), "{}", text(&e));
}

#[test]
fn 読み直した知らせに_どの設定のファイルかを出す() {
    let t = Tmp::new("cfg-label");
    let user = t.path("config.toml");
    let proj = t.path("proj/.syake/config.toml");
    std::fs::create_dir_all(proj.parent().unwrap()).unwrap();
    std::fs::write(&user, "").unwrap();
    std::fs::write(&proj, "").unwrap();
    let mut e = ed("");
    e.set_config_paths(vec![user.clone(), proj.clone()]);
    let sep = e.path_sep();
    let proj_label = format!("プロジェクトの設定（.syake{sep}config.toml）");
    std::fs::write(&proj, "[editor]\ntab_width = 2\n").unwrap();
    e.check_config();
    assert_eq!(echo(&e), format!("{proj_label}を読み直した"));
    std::fs::write(&user, "[editor]\ntab_width = 3\n").unwrap();
    e.check_config();
    assert_eq!(echo(&e), format!("設定（{}）を読み直した", home_short(&e, &user)));
    // M-x reload-config（変わっていなければ、あるファイルすべて）
    keys(&mut e, "M-x");
    typing(&mut e, 1, "reload-config\n");
    assert_eq!(echo(&e), format!("設定（{}）と{proj_label}を読み直した", home_short(&e, &user)));
}

#[test]
fn 設定を保存したら読み直し_エラーなら前の設定のまま() {
    let t = Tmp::new("cfg-reload");
    let (mut e, p) = with_config(&t, "[editor]\ntab_width = 4\n");
    assert_eq!(screen(&mut e)[0], "a   b");
    // 書き換えると読み直す（監視やフォーカスのきっかけで check_config が呼ばれる）
    std::fs::write(&p, "[editor]\ntab_width = 2\n[keys]\n\"C-z\" = \"move-end-of-line\"\n").unwrap();
    e.check_config();
    assert_eq!(echo(&e), format!("設定（{}）を読み直した", home_short(&e, &p)));
    assert_eq!(screen(&mut e)[0], "a b");
    keys(&mut e, "C-z");
    assert_eq!(lc(&e), (0, 3), "キーバインドも変わる");
    // エラーがあれば、どれも当てはめない
    std::fs::write(&p, "[editor]\ntab_width = 3\nkill_ring_max = \"x\"\n").unwrap();
    e.check_config();
    let dir = t.0.file_name().unwrap().to_string_lossy().into_owned();
    let msg = format!(
        "設定のエラー（前の設定のまま）: {dir}/config.toml:3:17: editor.kill_ring_max: 整数を書く（string が書いてある）"
    );
    assert_eq!(echo(&e), msg, "エコー領域には短い名前");
    let full = format!("{}:3:17:", p.display());
    assert!(e.bufs.values().any(|b| b.name == MESSAGES && b.buf.text().contains(&full)), "*Messages* にはフルパス");
    assert_eq!(e.views[&1].settings.tab_width, 2);
    keys(&mut e, "C-a C-z");
    assert_eq!(lc(&e), (0, 3));
    // 同じ中身なら、何度も知らせない
    keys(&mut e, "C-a");
    e.check_config();
    assert_eq!(echo(&e), "");
    // ファイルを消せば既定に戻る
    std::fs::remove_file(&p).unwrap();
    e.check_config();
    assert_eq!(e.views[&1].settings.tab_width, 8);
}

#[test]
fn 起動のときの設定のエラーは最初のクライアントに知らせる() {
    let t = Tmp::new("cfg-startup");
    let p = t.path("config.toml");
    std::fs::write(&p, "[editor]\nno_such = 1\n").unwrap();
    let mut e = Editor::new(t.0.clone());
    e.set_config_paths(vec![p.clone()]);
    e.add_view(1, term(100, 6));
    assert!(echo(&e).contains("editor.no_such という設定は無い"), "{}", echo(&e));
}

#[test]
fn 端末のプロファイルはビューごと() {
    let t = Tmp::new("cfg-profile");
    let text = "[profile.wez]\nwhen = { term = \"wezterm\" }\n[profile.wez.display]\nambiguous_width = 2\n";
    let (mut e, _) = with_config(&t, text);
    e.add_view(2, TermInfo { cols: 20, rows: 6, term_program: Some("WezTerm".into()), ..Default::default() });
    assert_eq!(e.views[&1].settings.ambiguous_width, 1);
    assert_eq!(e.views[&2].settings.ambiguous_width, 2);
    assert_eq!(e.global.ambiguous_width, 1);
}

#[test]
fn ファイルの文字コードの設定() {
    let t = Tmp::new("cfg-files");
    let text = "[files]\ncharset = \"windows-1252\"\nnew_file_coding = \"utf-8-dos\"\n";
    let (mut e, _) = with_config(&t, text);
    let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("日本語\n");
    std::fs::write(t.path("a.txt"), &bytes).unwrap();
    open(&mut e, &t.path("a.txt"));
    assert!(mode_line(&mut e).contains("windows-1252 LF"), "推測より先に試す: {}", mode_line(&mut e));
    open(&mut e, &t.path("new.txt"));
    assert!(mode_line(&mut e).contains("UTF-8 CRLF"), "{}", mode_line(&mut e));
}

#[test]
fn 検索と自動保存の設定() {
    let t = Tmp::new("cfg-misc");
    let (mut e, _) = with_config(&t, "[search]\ncase_fold = \"respect\"\n[autosave]\nenabled = false\n");
    let n = e.cur(1).buf.len_bytes();
    e.cur_mut(1).buf.edit(0..n, "Foo foo\n");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "foo");
    assert_eq!(e.point(1), 7, "小文字だけでも区別する");
    keys(&mut e, "RET");
    // 自動保存しない
    let a = t.path("as");
    std::fs::create_dir_all(&a).unwrap();
    e.autosave = Some(crate::autosave::AutoSave::sync(a.clone()));
    let f = t.path("f.txt");
    std::fs::write(&f, "x\n").unwrap();
    open(&mut e, &f);
    typing(&mut e, 1, "y");
    let t0 = Instant::now();
    e.autosave_tick(t0);
    assert_eq!(e.autosave_tick(t0 + std::time::Duration::from_secs(60)), None);
    assert_eq!(std::fs::read_dir(&a).unwrap().count(), 0);
}

#[test]
fn 設定のファイルを開くと雛形を入れ_保存すれば読む() {
    let t = Tmp::new("cfg-template");
    let p = t.path("sub/config.toml");
    let mut e = ed("");
    e.set_config_paths(vec![p.clone()]);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "find-config-file");
    keys(&mut e, "RET");
    assert!(text(&e).starts_with("# syake-editor の設定"), "{}", text(&e));
    assert!(echo(&e).contains("雛形を入れた"));
    // tab_width のコメントを外して保存する
    let s = text(&e);
    let at = s.find("# tab_width = 8").unwrap();
    e.cur_mut(1).buf.edit(at..at + "# tab_width = 8".len(), "tab_width = 4");
    let at = s.find("# [editor]").unwrap();
    e.cur_mut(1).buf.edit(at..at + 2, "");
    save(&mut e);
    assert_eq!(e.views[&1].settings.tab_width, 4, "保存したら読み直す");
}

#[test]
fn 拡張のファイルを開くと雛形を入れる() {
    let (mut e, t) = ext_ed("", "");
    let dir = t.path("conf/syake");
    e.set_config_paths(vec![dir.join("config.toml"), t.path("project/config.toml")]);
    let open = |e: &mut Editor| {
        keys(e, "M-x");
        typing(e, 1, "find-init-file\n");
    };
    open(&mut e);
    assert_eq!(e.cur(1).file.as_ref().unwrap().path, dir.join("init.scm"));
    assert!(text(&e).starts_with(";;; init.scm\n;;;\n;;; Scheme で書く"), "{}", text(&e));
    assert!(echo(&e).contains("雛形を入れた"), "{}", echo(&e));
    save(&mut e);
    assert!(dir.join("init.scm").exists(), "フォルダが無くても保存できる: {}", echo(&e));
    // 見本のコメントを外せば、そのまま動く
    let sample: String =
        text(&e).lines().skip_while(|l| !l.starts_with(";; (")).map(|l| l[3..].to_string() + " ").collect();
    eval(&mut e, &sample);
    // もうあれば、そのまま開く
    keys(&mut e, "C-x k RET");
    std::fs::write(dir.join("init.scm"), "(define x 1)\n").unwrap();
    open(&mut e);
    assert_eq!(text(&e), "(define x 1)\n");
    // 雛形のコマンドは使える
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "t\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "insert-rule\n");
    assert_eq!(text(&e), "----\n");
    // 設定を読まずに起動していれば、開かない
    e.set_config_paths(Vec::new());
    open(&mut e);
    assert!(echo(&e).contains("設定のファイルを使っていない"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// 構文のハイライト（手順 10）
// ---------------------------------------------------------------------------

/// Rust の文法を読み込んだことにしたエディタ（40 桁 × 8 行）
fn ed_rust() -> Editor {
    let mut e = ed("");
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    e.resize(1, 40, 8);
    e
}

/// 画面の行 `row` の、色の付いた部分（文字列と色の番号）。編集スレッドと同じく、差分の再解析を済ませてから描く
fn faces(e: &mut Editor, row: usize) -> Vec<(String, u8)> {
    e.reparse_syntax();
    faces_now(e, row)
}

/// 差分の再解析をせずに描いたときの `faces`（キー入力の直後の描画）
fn faces_now(e: &mut Editor, row: usize) -> Vec<(String, u8)> {
    let (rows, _) = e.render(1).unwrap();
    rows[row].iter().filter(|s| s.face != face::NONE).map(|s| (s.text.clone(), s.face)).collect()
}

#[test]
fn ファイルを開くと裏で解析し_色を付ける() {
    let t = Tmp::new("hl-open");
    let p = t.path("a.rs");
    std::fs::write(&p, "fn main() {\n    // c\n}\n").unwrap();
    let mut e = ed_rust();
    open(&mut e, &p);
    e.wait_syntax();
    assert_eq!(faces(&mut e, 0), [("fn".to_string(), face::KEYWORD), ("main".into(), face::FUNCTION)]);
    assert_eq!(faces(&mut e, 1), [("// c".to_string(), face::COMMENT)]);
    // リージョンの中でも構文の色は残る（スタイルと重ねる）
    keys(&mut e, "C-SPC C-f C-f");
    let (rows, _) = e.render(1).unwrap();
    assert_eq!((rows[0][0].text.as_str(), rows[0][0].style, rows[0][0].face), ("fn", style::REGION, face::KEYWORD));
    assert!(mode_line(&mut e).contains("L1 C2  (Rust)"), "{}", mode_line(&mut e));
}

#[test]
fn 大きなファイルには色を付けず_長い行は見える所だけに付ける() {
    let t = Tmp::new("hl-large");
    let mut e = ed_rust();
    // 1 行が 200 KB ほど（とても長い行の、途中を見せる）
    let long = "fn a() { b(1); } ".repeat(12_000);
    std::fs::write(t.path("long.rs"), format!("{long}\nfn z() {{}}\n")).unwrap();
    open(&mut e, &t.path("long.rs"));
    e.wait_syntax();
    let kw = ("fn".to_string(), face::KEYWORD);
    assert!(faces(&mut e, 0).contains(&kw));
    keys(&mut e, "C-e");
    assert!((0..6).any(|r| faces(&mut e, r).contains(&kw)), "行の末尾の辺りにも色が付く");
    keys(&mut e, "M->");
    let last: Vec<_> = (0..6).flat_map(|r| faces(&mut e, r)).collect();
    assert!(last.contains(&("z".to_string(), face::FUNCTION)), "長い行の次の行にも: {last:?}");
    // 設定より大きいファイル
    e.global.syntax_max_file_mib = 1;
    std::fs::write(t.path("big.rs"), "fn a() {}\n".repeat(120_000)).unwrap();
    open(&mut e, &t.path("big.rs"));
    e.wait_syntax();
    assert!(faces(&mut e, 0).is_empty());
    let m = e.bufs[&e.buffer_by_name(MESSAGES).unwrap()].buf.text();
    assert!(m.contains("big.rs は 1 MiB より大きいので、色を付けない"), "{m}");
    // 設定を変えると付く
    e.global.syntax_max_file_mib = 5;
    e.apply_syntax_setting();
    e.wait_syntax();
    assert!(faces(&mut e, 0).contains(&kw));
}

#[test]
fn 編集すると差分の再解析で色が変わる() {
    let t = Tmp::new("hl-edit");
    let p = t.path("a.rs");
    std::fs::write(&p, "fn main() {}\nstruct S;\n").unwrap();
    let mut e = ed_rust();
    open(&mut e, &p);
    e.wait_syntax();
    typing(&mut e, 1, "// ");
    // キー入力の直後の描画では再解析をしない。古い構文木の位置をずらして色を付けるので、後ろの行の色はそのまま
    assert_eq!(faces_now(&mut e, 1), [("struct".to_string(), face::KEYWORD), ("S".into(), face::TYPE)]);
    assert_eq!(faces_now(&mut e, 0)[0], ("fn".to_string(), face::KEYWORD), "まだ古い色");
    // 描画の後で再解析すると、色が変わる
    assert!(e.reparse_syntax());
    assert!(!e.reparse_syntax(), "編集が無ければ再解析しない");
    assert_eq!(faces(&mut e, 0), [("// fn main() {}".to_string(), face::COMMENT)]);
    assert_eq!(faces(&mut e, 1), [("struct".to_string(), face::KEYWORD), ("S".into(), face::TYPE)]);
    // 複数行のコメントを開くと、後ろの行も変わる
    keys(&mut e, "C-/ M-<");
    typing(&mut e, 1, "/*");
    assert_eq!(faces(&mut e, 1), [("struct S;".to_string(), face::COMMENT)]);
    keys(&mut e, "C-/");
    assert_eq!(faces(&mut e, 0)[0], ("fn".to_string(), face::KEYWORD));
    // 外部の変更（差分を編集として当てる）にも追従する
    std::fs::write(&p, "fn main() {}\nconst N: u8 = 1;\n").unwrap();
    e.check_files();
    assert_eq!(faces(&mut e, 1)[0], ("const".to_string(), face::KEYWORD));
    assert!(faces(&mut e, 1).contains(&("1".to_string(), face::CONSTANT)));
}

#[test]
fn 設定で色を付けないようにできる() {
    let t = Tmp::new("hl-config");
    let (mut e, cfg) = with_config(&t, "[syntax]\nenabled = false\n");
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    let p = t.path("a.rs");
    std::fs::write(&p, "fn main() {}\n").unwrap();
    open(&mut e, &p);
    e.wait_syntax();
    assert!(faces(&mut e, 0).is_empty());
    assert!(mode_line(&mut e).contains("(Rust)"), "言語はわかる");
    std::fs::write(&cfg, "[syntax]\nenabled = true\n").unwrap();
    e.check_config();
    e.wait_syntax();
    assert_eq!(faces(&mut e, 0)[0], ("fn".to_string(), face::KEYWORD));
    std::fs::write(&cfg, "").unwrap();
    e.check_config();
    assert_eq!(faces(&mut e, 0)[0], ("fn".to_string(), face::KEYWORD), "既定は色を付ける");
}

#[test]
fn 拡張で言語を足す() {
    let t = Tmp::new("define-language");
    for (f, text) in [("a.zzq", "f(x) -- c\n"), ("Zzqfile", "x\n"), ("run", "#!/usr/bin/env zzq3\n"), ("b.txt", "x\n")]
    {
        std::fs::write(t.path(f), text).unwrap();
    }
    let (mut e, _t) = ext_ed(
        "",
        r##"(define-language zzq "Zz"
  (extensions ".zzq") (files "Zzqfile") (interpreters "zzq") (comment "--")
  (block-comment "{-" "-}") (block-quotes "\"\"\"") (quotes "'") (symbols "?") (indent 3)
  (lsp "zzq-ls" "--stdio"))"##,
    );
    e.highlighter.set_user_dir(t.path("grammars"));
    for f in ["Zzqfile", "run", "a.zzq"] {
        open(&mut e, &t.path(f));
        assert!(mode_line(&mut e).contains("(Zz)"), "{f}: {}", mode_line(&mut e));
    }
    e.wait_syntax();
    // 文法が無ければ、置き場所を知らせる
    let m = e.bufs[&e.buffer_by_name(MESSAGES).unwrap()].buf.text();
    assert_eq!(m.matches("文法のライブラリが").count(), 1, "{m}");
    assert!(m.contains("zzq."), "{m}");
    let l = crate::syntax::named("zzq").unwrap();
    let r = l.rules.as_ref().unwrap();
    assert_eq!((r.comments, r.quotes, r.symbols, r.indent), (&["--"][..], &['\''][..], "?", 3));
    assert_eq!(e.ext.servers["zzq"], ["zzq-ls", "--stdio"]);
    assert_eq!((r.block_comment, r.block_quotes), (Some(("{-", "-}")), &["\"\"\""][..]));
    // 構文木が無くても、行をまたぐコメントと文字列を見分ける
    let id = 1;
    assert_eq!(
        press_at(&mut e, "|(a {- ) \n -} \"\"\" ' \n ) \"\"\")b", "C-M-f"),
        "(a {- ) \n -} \"\"\" ' \n ) \"\"\")|b"
    );
    assert!(e.in_string_or_comment(id, 9));
    assert!(!e.in_string_or_comment(id, 13));
    // コメントの印は、M-; などにも効く
    assert_eq!(super::indent::line_comment("zzq"), ["--"]);
    // 組み込みの言語のサーバーも決められる
    eval(&mut e, r#"(set-language-server! "clojure" '("clojure-lsp"))"#);
    assert_eq!(e.ext.servers["clojure"], ["clojure-lsp"]);
    // 間違い
    for (code, want) in [
        (r#"(define-language rust "R")"#, "rust は組み込みの言語"),
        (r#"(define-language "../x" "X")"#, "英数字と - と _"),
        (r#"(define-language zzr "R" (extension "r"))"#, "extension という項目は無い"),
        (r#"(define-language zzr "R" (block-comment "a"))"#, "block-comment は"),
        (r#"(define-language zzr "R" (indent 0))"#, "1 から 16"),
        (r#"(define-language zzr "R" (files 1))"#, "files の値は文字列"),
    ] {
        eval(&mut e, code);
        assert!(echo(&e).contains(want), "{code}: {}", echo(&e));
    }
    assert!(crate::syntax::named("zzr").is_none());
}

#[test]
fn 足した言語の文法を取ってきて作る() {
    let t = Tmp::new("install-grammar");
    std::fs::create_dir_all(t.path("repo")).unwrap();
    crate::grammar::tests::repo(&t.path("repo"), "", "zzo");
    std::fs::write(t.path("a.zzo"), "* Head\n").unwrap();
    let (mut e, _t) = ext_ed(
        "",
        &format!(
            r#"(define-language zzo "Zzo" (extensions "zzo") (source {:?}))
(define-language zzn "Zzn" (extensions "zzn"))"#,
            t.path("repo").display().to_string()
        ),
    );
    e.highlighter.set_user_dir(t.path("grammars"));
    open(&mut e, &t.path("a.zzo"));
    e.wait_syntax();
    assert!(echo(&e).contains("M-x install-language-grammar"), "{}", echo(&e));
    let finish = |e: &mut Editor| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while echo(e).contains("作っている") && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
            e.poll_ext();
        }
    };
    // 今のバッファの言語が既定。どこから取るかを見せて確かめる
    mx(&mut e, "install-language-grammar");
    keys(&mut e, "RET");
    let shown = screen(&mut e).join("\n");
    assert!(shown.contains("Zzo の文法を"), "{shown}");
    keys(&mut e, "n");
    assert!(!t.path("grammars/zzo").exists());
    mx(&mut e, "install-language-grammar");
    keys(&mut e, "RET y");
    finish(&mut e);
    assert_eq!(echo(&e), "Zzo の文法を入れた");
    // 開いているバッファに、すぐ色が付く
    e.wait_syntax();
    assert_eq!(faces(&mut e, 0)[0].1, face::KEYWORD);
    // 読み込んだ後で作り直したら、起動し直すように言う
    mx(&mut e, "install-language-grammar");
    keys(&mut e, "RET y");
    finish(&mut e);
    assert!(echo(&e).contains("起動し直す"), "{}", echo(&e));
    // source が無ければ、場所を尋ねる
    mx(&mut e, "install-language-grammar");
    typing(&mut e, 1, "zzn");
    keys(&mut e, "RET");
    typing(&mut e, 1, "http://example.com/x");
    keys(&mut e, "RET y");
    assert!(echo(&e).contains("https://"), "{}", echo(&e));
    eval(&mut e, r#"(define-language zzm "M" (source))"#);
    assert!(echo(&e).contains("(source \"URL\""), "{}", echo(&e));
}

#[test]
fn 文法を読み込めなければ_言語ごとに一度だけ知らせる() {
    let t = Tmp::new("hl-missing");
    let mut e = ed("");
    e.highlighter = crate::syntax::Highlighter::new(vec![t.path("grammars")]);
    for n in ["a.json", "b.json"] {
        std::fs::write(t.path(n), "{}\n").unwrap();
    }
    open(&mut e, &t.path("a.json"));
    e.wait_syntax();
    assert!(echo(&e).starts_with("JSON の文法を読み込めないので、色を付けない: "), "{}", echo(&e));
    assert!(echo(&e).contains("syake_grammar_json"), "{}", echo(&e));
    open(&mut e, &t.path("b.json"));
    e.wait_syntax();
    assert!(echo(&e).starts_with("b.json を開いた"), "{}", echo(&e));
    let m = e.buffer_by_name(MESSAGES).unwrap();
    assert_eq!(e.bufs[&m].buf.text().matches("JSON の文法を読み込めない").count(), 1);
    assert!(mode_line(&mut e).contains("(JSON)"));
}

#[test]
fn 名前を変えて保存すると言語が変わる() {
    let t = Tmp::new("hl-rename");
    let (mut e, _) = opened(&t, "a.txt", "fn main() {}\n");
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    assert!(!mode_line(&mut e).contains('('));
    e.write_file(1, t.path("a.rs"), false);
    e.wait_syntax();
    assert!(mode_line(&mut e).contains("(Rust)"));
    assert_eq!(faces(&mut e, 0)[0], ("fn".to_string(), face::KEYWORD));
}

// ---------------------------------------------------------------------------
// 差分（§5-3 の 2）
// ---------------------------------------------------------------------------

/// 差分のバッファの、見出しより後の行
fn diff_body(e: &Editor) -> Vec<String> {
    let t = text(e);
    t.lines().skip(4).map(String::from).collect()
}

#[test]
fn 外部の変更を前回見た時点からの差分で見る() {
    let t = Tmp::new("diff-reviewed");
    let (mut e, p) = opened(&t, "a.txt", "one\ntwo\nthree\n");
    keys(&mut e, "C-x C-d");
    assert!(echo(&e).contains("前回見た時点（開いた時点）から変わっていない"), "{}", echo(&e));
    // エージェントが書き換えた
    std::fs::write(&p, "one\nTWO\nthree\nfour\n").unwrap();
    e.check_files();
    assert!(echo(&e).contains("C-x C-d で変更を見る"), "{}", echo(&e));
    assert!(mode_line(&mut e).contains("[未確認の外部の変更]"));
    keys(&mut e, "C-x C-d");
    assert_eq!(e.cur(1).name, "*diff a.txt*");
    assert!(e.cur(1).read_only);
    assert!(text(&e).starts_with("a.txt: 前回見た時点（開いた時点）からの変更\n"), "{}", text(&e));
    assert_eq!(diff_body(&e), ["@@ -1,3 +1,4 @@", " one", "-two", "+TWO", " three", "+four"]);
    assert_eq!(lc(&e).0, 4, "最初の変更の塊の見出しにいる");
    // 色（行ごと）
    e.resize(1, 100, 20);
    keys(&mut e, "M-<");
    let (rows, _) = e.render(1).unwrap();
    let face_of = |start: &str| {
        rows.iter()
            .find(|r| r.iter().map(|s| s.text.as_str()).collect::<String>().starts_with(start))
            .map(|r| r[0].face)
    };
    assert_eq!(face_of("a.txt: "), Some(face::DIFF_HEADER));
    assert_eq!(face_of("+++ "), Some(face::DIFF_HEADER));
    assert_eq!(face_of("@@ "), Some(face::DIFF_HUNK));
    assert_eq!(face_of("-two"), Some(face::DIFF_REMOVED));
    assert_eq!(face_of("+TWO"), Some(face::DIFF_ADDED));
    assert_eq!(face_of(" one"), Some(face::NONE));
    e.resize(1, 20, 6);
    // 自分の編集も差分に出る（確認済みにするまで）
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "a.txt");
    keys(&mut e, "M-> x");
    keys(&mut e, "C-x C-d");
    // 末尾に改行の無い行を加えた
    assert_eq!(diff_body(&e)[5..], ["+four", "+x", "\\ ファイルの末尾に改行が無い"]);
    // r で確認済みにすると、差分は無くなり、モードラインの印も消える
    keys(&mut e, "r");
    assert!(echo(&e).contains("a.txt を確認済みにした"), "{}", echo(&e));
    assert_eq!(diff_body(&e), ["（変更は無い）"]);
    keys(&mut e, "q");
    assert!(!mode_line(&mut e).contains("未確認"));
    keys(&mut e, "C-x C-d");
    assert!(echo(&e).contains("前回見た時点（0 秒前に確認済み）から変わっていない"), "{}", echo(&e));
    // 保存しても確認済みにはならない
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\nTWO\nthree\nfour\n");
}

#[test]
fn 差分の塊を移動し_元の位置へ飛ぶ() {
    let t = Tmp::new("diff-goto");
    let old: String = (1..=20).map(|i| format!("line{i}\n")).collect();
    let (mut e, p) = opened(&t, "a.txt", &old);
    std::fs::write(&p, old.replace("line3\n", "LINE3\n").replace("line15\n", "LINE15\n")).unwrap();
    e.check_files();
    keys(&mut e, "C-x C-d");
    let first = lc(&e).0;
    keys(&mut e, "n");
    let second = lc(&e).0;
    assert!(second > first);
    assert_eq!(e.cur(1).buf.line(second), "@@ -12,7 +12,7 @@");
    keys(&mut e, "n");
    assert_eq!(echo(&e), "これより後に変更は無い");
    keys(&mut e, "p");
    assert_eq!(lc(&e).0, first);
    // 見出しの上の RET は、最初に変わった行へ
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "a.txt");
    assert_eq!(lc(&e), (2, 0));
    // 加えた行の上の RET は、同じ桁へ。差分を作った後に元のバッファを変えても、編集ログで追う
    keys(&mut e, "C-x b RET");
    assert_eq!(e.cur(1).name, "*diff a.txt*");
    keys(&mut e, "C-x b RET M-< C-o C-x b RET");
    assert!(mode_line(&mut e).contains("[古い。g で作り直す]"), "{}", mode_line(&mut e));
    keys(&mut e, "n C-n C-n C-n C-n C-n C-f C-f C-f");
    assert_eq!(e.cur(1).buf.line(lc(&e).0), "+LINE15");
    keys(&mut e, "RET");
    assert_eq!(lc(&e), (15, 2), "1 行入れたので、1 行下");
    // g で作り直すと、古いの印は消える
    keys(&mut e, "C-x b RET g");
    assert!(!mode_line(&mut e).contains("古い"));
    // 差分のバッファは変えられない。ふつうのキーも使える
    keys(&mut e, "C-d");
    assert!(echo(&e).contains("読み取り専用"), "{}", echo(&e));
}

#[test]
fn 未保存の変更をディスクの内容と比べる() {
    let t = Tmp::new("diff-file");
    let (mut e, _) = opened(&t, "a.txt", "a\nb\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "diff-buffer-with-file\n");
    assert_eq!(echo(&e), "a.txt に未保存の変更は無い");
    keys(&mut e, "C-k");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "diff-buffer-with-file\n");
    assert!(text(&e).starts_with("a.txt: 未保存の変更\n"), "{}", text(&e));
    assert!(text(&e).contains("（ディスク）\n"), "{}", text(&e));
    assert_eq!(diff_body(&e), ["@@ -1,2 +1,2 @@", "-a", "+", " b"]);
    // 保存すると古くなる
    keys(&mut e, "q");
    save(&mut e);
    keys(&mut e, "C-x b RET");
    assert!(mode_line(&mut e).contains("[古い。g で作り直す]"));
    keys(&mut e, "g");
    assert_eq!(diff_body(&e), ["（変更は無い）"]);
    // ファイルの無いバッファ
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "*scratch*\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "diff-buffer-with-file\n");
    assert_eq!(echo(&e), "*scratch* にはファイルが無い");
}

#[test]
fn 元のバッファを閉じたら差分のバッファで知らせる() {
    let t = Tmp::new("diff-killed");
    let (mut e, _) = opened(&t, "a.txt", "a\n");
    keys(&mut e, "x C-x C-d");
    let a = e.buffer_by_name("a.txt").unwrap();
    e.bufs.get_mut(&a).unwrap().buf.set_base();
    e.kill_buffer_now(a);
    let d = e.buffer_by_name("*diff a.txt*").unwrap();
    e.switch_to(1, d);
    assert!(mode_line(&mut e).contains("[元のバッファが無い]"));
    keys(&mut e, "C-n RET");
    assert_eq!(echo(&e), "元のバッファは閉じられた");
    keys(&mut e, "g");
    assert_eq!(echo(&e), "元のバッファは閉じられた");
}

#[test]
fn 端末の幅が広がって折り返しが減っても表示位置は壊れない() {
    let mut e = ed(&"x".repeat(100));
    // 20 桁では 6 行に折り返す。その 5 行目から表示している
    e.views.get_mut(&1).unwrap().top = render::Top { line: 0, row: 4 };
    e.resize(1, 200, 6);
    e.render(1).unwrap();
    assert_eq!(e.top(1), render::Top { line: 0, row: 0 });
    // ほかのクライアントが行を消して、表示の先頭の行が無くなった
    let mut e = ed("1\n2\n3\n4\n5\n6\n7\n8\n");
    e.views.get_mut(&1).unwrap().top = render::Top { line: 7, row: 0 };
    e.cur_mut(1).buf.edit(0..16, "");
    e.render(1).unwrap();
    assert_eq!(e.top(1).line, 0);
}

// ---------------------------------------------------------------------------
// $EDITOR として待つ（syake --wait。§5-3 の 4）
// ---------------------------------------------------------------------------

#[test]
fn c_x_シャープで保存して終え_待つために開いたバッファは閉じる() {
    let t = Tmp::new("wait");
    let p = t.path("COMMIT_EDITMSG");
    std::fs::write(&p, "\n# コメント\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    assert!(echo(&e).contains("編集が終わったら C-x #"), "{}", echo(&e));
    typing(&mut e, 1, "fix: 直した");
    keys(&mut e, "C-x #");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "fix: 直した\n# コメント\n", "保存した");
    assert_eq!(e.finished, [(1, false)]);
    assert!(e.buffer_by_name("COMMIT_EDITMSG").is_none(), "待つために開いたので閉じた");
    assert!(echo(&e).contains("COMMIT_EDITMSG の編集を終えた"), "{}", echo(&e));
}

#[test]
fn 複数のファイルは順に終え_開いていたバッファは残す() {
    let t = Tmp::new("wait-multi");
    let (a, b) = (t.path("a.txt"), t.path("b.txt"));
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    let mut e = ed("");
    // a.txt はもともと開いていた
    open(&mut e, &a);
    e.open_file(1, &a, true);
    e.open_file(1, &b, true);
    assert_eq!(e.cur(1).name, "b.txt");
    keys(&mut e, "C-x #");
    assert!(e.finished.is_empty());
    assert_eq!(e.cur(1).name, "a.txt", "残っている方へ移る");
    assert!(echo(&e).contains("あと 1 個"), "{}", echo(&e));
    assert!(e.buffer_by_name("b.txt").is_none());
    keys(&mut e, "C-x #");
    assert_eq!(e.finished, [(1, false)]);
    assert!(e.buffer_by_name("a.txt").is_some(), "もともと開いていたので残す");
    // 待っていないときの C-x #
    e.finished.clear();
    keys(&mut e, "C-x #");
    assert!(echo(&e).starts_with("待っているファイルは無い"), "{}", echo(&e));
    assert!(e.finished.is_empty());
}

#[test]
fn 取りやめると保存せず_閉じただけなら終えない() {
    let t = Tmp::new("wait-abort");
    let p = t.path("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "server-edit-abort\n");
    assert_eq!(e.finished, [(1, true)]);
    assert!(e.buffer_by_name("a.txt").is_none(), "変更が無いので閉じた");
    // 変更があれば、取りやめても閉じない（失わない）。ディスクは変えない
    e.finished.clear();
    e.open_file(1, &p, true);
    typing(&mut e, 1, "x");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "server-edit-abort\n");
    assert_eq!(e.finished, [(1, true)]);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\n");
    assert!(e.buffer_by_name("a.txt").is_some());
    // バッファを閉じても終えない（emacs とは違う）。その後の C-x # で、保存せずに終えたことにする
    let mut e = ed("");
    e.open_file(1, &p, true);
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x k RET");
    typing(&mut e, 1, "y");
    assert!(e.buffer_by_name("a.txt").is_none());
    assert!(e.finished.is_empty(), "閉じただけでは戻らない");
    assert!(echo(&e).contains("C-x # で、保存せずに編集を終える"), "{}", echo(&e));
    // 開き直せば、また待っているファイル（C-x # で保存して終える）
    open(&mut e, &p);
    keys(&mut e, "C-x k RET");
    keys(&mut e, "C-x #");
    assert_eq!(e.finished, [(1, false)]);
    assert!(echo(&e).contains("保存せずに編集を終えた"), "{}", echo(&e));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\n");
    // 2 つ待っていて 1 つを閉じても、残りを C-x # で終えれば戻る
    let b = t.path("b.txt");
    std::fs::write(&b, "b\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    e.open_file(1, &b, true);
    keys(&mut e, "C-x k RET");
    assert!(e.finished.is_empty());
    assert_eq!(e.cur(1).name, "a.txt");
    keys(&mut e, "C-x #");
    assert_eq!(e.finished, [(1, false)]);
    // ほかのバッファを見ていれば、C-x # は残っている待っているファイルへ移る
    let mut e = ed("");
    e.open_file(1, &p, true);
    e.open_file(1, &b, true);
    keys(&mut e, "C-x k RET C-x b");
    typing(&mut e, 1, "*scratch*\n");
    keys(&mut e, "C-x #");
    assert!(e.finished.is_empty());
    assert_eq!(e.cur(1).name, "a.txt");
    // 開けないもの（ディレクトリ）だけなら、すぐに取りやめる
    let mut e = ed("");
    e.open_file(1, &t.0, true);
    assert_eq!(e.finished, [(1, true)]);
}

#[test]
fn wait_の_c_x_c_c_は取りやめるか尋ねる() {
    let t = Tmp::new("wait-quit");
    let p = t.path("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    // 変更が無くても尋ねる。n なら編集に戻る
    keys(&mut e, "C-x C-c");
    assert!(echo_line(&mut e).contains("変更をとりやめますか？"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "n");
    assert!(e.finished.is_empty());
    assert!(echo(&e).contains("編集に戻った"), "{}", echo(&e));
    assert_eq!(e.cur(1).name, "a.txt");
    // y なら server-edit-abort と同じ（保存しない。終了コードは 0 でない）
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x C-c");
    typing(&mut e, 1, "y");
    assert_eq!(e.finished, [(1, true)]);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\n");
    // 待っていなければ、尋ねずにクライアントを終える
    let mut e = ed("");
    keys(&mut e, "C-x C-c");
    assert_eq!(e.finished, [(1, false)]);
}

#[test]
fn undo_の履歴をファイルに残す() {
    let t = Tmp::new("undo-file");
    let (p, dir) = (t.path("a.txt"), t.path("undo"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&p, "one\n").unwrap();
    let start = |on: bool| {
        let mut e = ed("");
        e.global.undo_history = on;
        e.undo_dir = Some(dir.clone());
        e.autosave = Some(AutoSave::sync(t.path("as")));
        e.find_file(1, &p, false);
        e
    };
    let files = || std::fs::read_dir(&dir).unwrap().count();
    // 既定では残さない
    assert!(!ed("").global.undo_history);
    let mut e = start(false);
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x C-s");
    assert_eq!(files(), 0);
    // 残して、開き直す
    let mut e = start(true);
    typing(&mut e, 1, "日本");
    keys(&mut e, "C-x C-s C-e");
    typing(&mut e, 1, "Z");
    keys(&mut e, "C-x C-s");
    assert_eq!(files(), 1);
    // 保存していない編集は残らない
    typing(&mut e, 1, "!!");
    let mut e = start(true);
    assert_eq!(text(&e), "日本xoneZ\n");
    assert!(!e.cur(1).buf.is_modified());
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "日本xone\n");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "xone\n");
    assert!(e.cur(1).buf.is_modified());
    keys(&mut e, "C-M-_ C-M-_");
    assert_eq!(text(&e), "日本xoneZ\n");
    assert!(!e.cur(1).buf.is_modified());
    // 外で変わっていれば使わない。壊れていても使わない
    std::fs::write(&p, "日本xoneY\n").unwrap();
    assert!(!start(true).cur(1).buf.can_undo());
    std::fs::write(&p, "日本xoneZ\n").unwrap();
    assert!(start(true).cur(1).buf.can_undo());
    let f = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let mut bytes = std::fs::read(&f).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&f, bytes).unwrap();
    assert!(!start(true).cur(1).buf.can_undo());
    // --wait のファイルは残さない
    std::fs::remove_file(&f).unwrap();
    let mut e = start(true);
    e.open_file(1, &p, true);
    typing(&mut e, 1, "w");
    keys(&mut e, "C-x C-s");
    assert_eq!(files(), 0);
}

#[test]
fn 起動のオプションでプレビューを画面いっぱいに出す() {
    let t = Tmp::new("want-preview");
    let (md, txt) = (t.path("a.md"), t.path("b.txt"));
    std::fs::write(&md, "# 見出し\n\n本文\n").unwrap();
    std::fs::write(&txt, "x\n").unwrap();
    let mut e = ed("");
    let open = |e: &mut Editor, p: &Path| {
        e.open_file(1, p, false);
        e.want_preview(1, p);
    };
    open(&mut e, &md);
    assert!(e.cur(1).preview.is_some() && e.views[&1].wins.others.is_empty());
    assert!(text(&e).contains("見出し") && !text(&e).contains("# 見出し"), "{}", text(&e));
    // 元のファイルへは C-x b で戻れる
    keys(&mut e, "C-x b RET");
    assert_eq!(e.cur(1).name, "a.md");
    // プレビューできなければ、開くだけにして知らせる
    open(&mut e, &txt);
    assert_eq!(e.cur(1).name, "b.txt");
    assert!(echo(&e).starts_with("b.txt を開いた（プレビューできるのは"), "{}", echo(&e));
    // 開くかを尋ねていれば、答えてから出す
    let big = t.path("c.md");
    std::fs::write(&big, b"# \0\n").unwrap();
    open(&mut e, &big);
    assert_eq!(e.cur(1).name, "b.txt");
    keys(&mut e, "y");
    assert!(e.cur(1).preview.is_some());
    // 開けなければ、その知らせを残す
    open(&mut e, &t.0);
    assert!(echo(&e).contains("開けない"), "{}", echo(&e));
    assert!(e.views[&1].want_preview.is_empty());
}

#[test]
fn 中の端末の_edit_は外側に出して_終われば端末に戻る() {
    let t = Tmp::new("outer-edit");
    let (p, q) = (t.path("a.txt"), t.path("b.txt"));
    std::fs::write(&p, "a\n").unwrap();
    std::fs::write(&q, "b\n").unwrap();
    let paths = |ps: &[&PathBuf]| ps.iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
    let mut e = ed("");
    // 端末のつもりのバッファ
    let term = e.create_buffer("*vterm*", Buffer::new());
    let (name, value) = e.inside_env(term);
    assert_eq!(name, syake_protocol::endpoint::INSIDE_ENV);
    let token: u64 = value.unwrap().to_str().unwrap().rsplit(':').next().unwrap().parse().unwrap();
    e.switch_to(1, term);
    e.outer_edit(50, token, &paths(&[&p]));
    assert_eq!(e.cur(1).name, "a.txt");
    assert!(echo(&e).contains("編集が終わったら C-x #"), "{}", echo(&e));
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x #");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "xa\n");
    // 終わりを知らせるのは、呼び出した接続だけ。外側のクライアントは終えない
    assert_eq!(std::mem::take(&mut e.finished), [(50, false)]);
    assert_eq!(e.views[&1].buf, term);
    assert!(e.buffer_by_name("a.txt").is_none());

    // 2 つなら順に終える。端末から C-x # でも、待っているファイルへ移る
    e.outer_edit(51, token, &paths(&[&p, &q]));
    keys(&mut e, "C-x #");
    assert!(e.finished.is_empty());
    assert_eq!(e.cur(1).name, "a.txt");
    e.switch_to(1, term);
    keys(&mut e, "C-x #");
    assert_eq!(e.cur(1).name, "a.txt");
    keys(&mut e, "C-x #");
    assert_eq!(std::mem::take(&mut e.finished), [(51, false)]);
    assert_eq!(e.views[&1].buf, term);

    // 取りやめる
    e.outer_edit(52, token, &paths(&[&p]));
    keys(&mut e, "M-x");
    typing(&mut e, 1, "server-edit-abort\n");
    assert_eq!(std::mem::take(&mut e.finished), [(52, true)]);
    assert_eq!(e.views[&1].buf, term);

    // バッファを閉じても終えず、その後の C-x # で、保存せずに終える
    e.outer_edit(53, token, &paths(&[&p]));
    keys(&mut e, "C-x k RET");
    assert!(e.finished.is_empty());
    keys(&mut e, "C-x #");
    assert_eq!(std::mem::take(&mut e.finished), [(53, false)]);

    // 呼び出した側が先に終わった: 変更が無ければ閉じ、あれば残す
    e.switch_to(1, term);
    e.outer_edit(54, token, &paths(&[&p]));
    e.outer_edit_gone(54);
    assert_eq!(e.views[&1].buf, term);
    assert!(e.buffer_by_name("a.txt").is_none());
    e.outer_edit(55, token, &paths(&[&p]));
    typing(&mut e, 1, "y");
    e.outer_edit_gone(55);
    assert_eq!(e.cur(1).name, "a.txt");
    assert!(e.finished.is_empty());
    keys(&mut e, "C-x #");
    assert!(echo(&e).starts_with("待っているファイルは無い"), "{}", echo(&e));

    // 端末が別のウィンドウなら、そのウィンドウに出す
    let mut e = ed("");
    let term = e.create_buffer("*vterm*", Buffer::new());
    let _ = e.inside_env(term);
    e.switch_to(1, term);
    keys(&mut e, "C-x 2 C-x o C-x b");
    typing(&mut e, 1, "*scratch*\n");
    e.outer_edit(56, 1, &paths(&[&p]));
    assert_eq!(e.cur(1).name, "a.txt");
    assert!(!e.views[&1].shows(term) && e.views[&1].shows(e.buffer_by_name("*scratch*").unwrap()));

    // 開けないものだけか、画面が無ければ、取りやめる
    e.finished.clear();
    e.outer_edit(57, 1, &paths(&[&t.0]));
    e.remove_view(1);
    e.outer_edit(58, 1, &paths(&[&q]));
    assert_eq!(e.finished, [(57, true), (58, true)]);
}

#[test]
fn kill_syake_は_c_x_c_c_と同じく終える() {
    let mut e = ed("");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "kill-syake\n");
    assert_eq!(e.finished, [(1, false)]);
    // --wait では、取りやめるか尋ねる
    let t = Tmp::new("kill-syake");
    let p = t.path("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "kill-syake\n");
    assert!(e.finished.is_empty());
    assert!(echo_line(&mut e).contains("変更をとりやめますか？"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "y");
    assert_eq!(e.finished, [(1, true)]);
}

#[test]
fn 外部で変わっていれば上書きするか尋ね_答えてから終える() {
    let t = Tmp::new("wait-conflict");
    let p = t.path("a.txt");
    std::fs::write(&p, "a\n").unwrap();
    let mut e = ed("");
    e.open_file(1, &p, true);
    typing(&mut e, 1, "x");
    std::fs::write(&p, "theirs\n").unwrap();
    keys(&mut e, "C-x #");
    assert!(echo_line(&mut e).contains("上書きして保存する？"), "{}", echo_line(&mut e));
    assert!(e.finished.is_empty(), "保存していないので、まだ終えない");
    typing(&mut e, 1, "y");
    keys(&mut e, "C-x #");
    assert_eq!(e.finished, [(1, false)]);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "xa\n");
}

// ---------------------------------------------------------------------------
// 端末のほかのペインへ送る（§5-3 の 3、§5-5）。端末は偽物を使う
// ---------------------------------------------------------------------------

mod fake_term {
    use std::sync::{Arc, Mutex};

    use syake_term::{Caps, Delivery, Env, Kind, Lines, PaneInfo, SplitReq, TermAdapter};

    /// 偽物の端末。ペインの一覧を持ち、送ったものとフォーカスを記録する
    #[derive(Clone, Default)]
    pub struct Fake {
        pub panes: Arc<Mutex<Vec<PaneInfo>>>,
        pub log: Arc<Mutex<Vec<String>>>,
    }

    pub fn pane(id: &str, title: &str) -> PaneInfo {
        PaneInfo { id: id.into(), title: Some(title.into()), cwd: Some("/p".into()), ..Default::default() }
    }

    struct Adapter(Fake, Kind);

    fn err(op: &str) -> syake_term::CliError {
        syake_term::CliError { op: op.into(), code: Some(1), message: "no such pane".into() }
    }

    impl Adapter {
        fn has(&self, pane: &str) -> bool {
            self.0.panes.lock().unwrap().iter().any(|p| p.id == pane)
        }
    }

    impl TermAdapter for Adapter {
        fn kind(&self) -> Kind {
            self.1
        }
        fn caps(&self) -> Caps {
            Caps::default()
        }
        fn self_pane(&self) -> Option<String> {
            None
        }
        fn list_panes(&self) -> syake_term::Result<Vec<PaneInfo>> {
            Ok(self.0.panes.lock().unwrap().clone())
        }
        fn split(&self, _: &SplitReq) -> syake_term::Result<String> {
            Err(err("split"))
        }
        fn send(&self, pane: &str, text: &str, how: Delivery) -> syake_term::Result<()> {
            if !self.has(pane) {
                return Err(err("send"));
            }
            let how = if how == Delivery::Paste { "paste" } else { "raw" };
            self.0.log.lock().unwrap().push(format!("{how} {pane} {text:?}"));
            Ok(())
        }
        fn get_text(&self, _: &str, _: Lines) -> syake_term::Result<String> {
            Ok(String::new())
        }
        fn focus(&self, pane: &str) -> syake_term::Result<()> {
            self.0.log.lock().unwrap().push(format!("focus {pane}"));
            Ok(())
        }
        fn kill(&self, _: &str) -> syake_term::Result<()> {
            Ok(())
        }
    }

    impl Fake {
        pub fn factory(&self) -> crate::term::Factory {
            let f = self.clone();
            Arc::new(move |kind: Kind, _: &Env| Box::new(Adapter(f.clone(), kind)) as Box<dyn TermAdapter>)
        }
        pub fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.log.lock().unwrap())
        }
    }
}

/// WezTerm のペイン 1 の中のクライアント（ビュー 1）。ペイン 2 は claude、ペイン 3 は zsh
fn ed_in_wezterm(text: &str) -> (Editor, fake_term::Fake) {
    let fake = fake_term::Fake::default();
    *fake.panes.lock().unwrap() =
        vec![fake_term::pane("1", "syake"), fake_term::pane("3", "zsh"), fake_term::pane("2", "✳ Claude Code")];
    let mut e = Editor::new(std::env::temp_dir());
    e.term = crate::term::TermJobs::inline(fake.factory());
    let env = [("TERM_PROGRAM", "WezTerm"), ("WEZTERM_PANE", "1"), ("WEZTERM_UNIX_SOCKET", "/s/gui-sock-1")];
    let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    e.add_view(1, TermInfo { cols: 60, rows: 10, env, ..Default::default() });
    let b = e.create_buffer("t", Buffer::from_text(text));
    e.switch_to(1, b);
    (e, fake)
}

#[test]
fn 文脈送り_最初は送り先を選び_次からは記憶したペインに送る() {
    let t = Tmp::new("send-context");
    std::fs::create_dir_all(t.path("src")).unwrap();
    let p = t.path("src/a.rs");
    std::fs::write(&p, "1\n2\n3\n4\n").unwrap();
    let (mut e, fake) = ed_in_wezterm("");
    e.project = Some(t.0.clone());
    open(&mut e, &p);
    // 2 行目から 3 行目の末尾（4 行目の先頭）まで
    keys(&mut e, "C-n C-SPC C-n C-n C-c C-a");
    e.poll_term();
    let m = e.views[&1].mini.as_ref().expect("ペインを尋ねる");
    assert!(m.prompt.starts_with("エージェントの送り先のペイン"), "{}", m.prompt);
    let c = m.comp.as_ref().unwrap();
    assert_eq!(c.cand(0).text, "2  ✳ Claude Code", "自分のペインは除き、エージェントらしいものを先に");
    assert_eq!(c.shown.len(), 2);
    keys(&mut e, "RET");
    e.poll_term();
    assert_eq!(fake.take(), ["paste 2 \"@src/a.rs#L2-3 \"", "focus 2"], "Enter は送らず、ペインへ移る");
    assert!(
        echo(&e).contains("@src/a.rs#L2-3 をエージェント（WezTerm のペイン 2「✳ Claude Code」）に送った"),
        "{}",
        echo(&e)
    );
    assert!(!e.cur(1).mark_active, "送ったらリージョンを解く");
    keys(&mut e, "C-c C-r");
    e.poll_term();
    let m = e.views[&1].mini.as_ref().expect("エージェントとは別に選ぶ");
    assert!(m.prompt.starts_with("シェルの送り先のペイン"), "{}", m.prompt);
    keys(&mut e, "C-g");
    fake.take();
    // 2 回目は尋ねない。リージョンが無ければファイルだけ、1 行ならその行
    keys(&mut e, "C-c C-a");
    e.poll_term();
    assert!(e.views[&1].mini.is_none());
    keys(&mut e, "C-a C-SPC C-e C-c C-a");
    e.poll_term();
    assert_eq!(fake.take(), ["paste 2 \"@src/a.rs \"", "focus 2", "paste 2 \"@src/a.rs#L4 \"", "focus 2"]);
    // C-u を付けると、参照ではなくリージョンの中身を貼り付ける
    keys(&mut e, "C-a C-SPC C-e C-u C-c C-a");
    e.poll_term();
    assert_eq!(fake.take(), ["paste 2 \"4\"", "focus 2"], "Enter は送らず、ペインへ移る");
    assert!(echo(&e).contains("エージェント（WezTerm のペイン 2「✳ Claude Code」）"), "{}", echo(&e));
    // 未保存の変更があれば、そう添える（エージェントはディスクの内容を読む）
    typing(&mut e, 1, "x");
    keys(&mut e, "C-c C-a");
    e.poll_term();
    assert!(
        echo(&e).ends_with("に送った（ペインを移った）。未保存の変更がある（エージェントはディスクの内容を読む）"),
        "{}",
        echo(&e)
    );
}

#[test]
fn ペインが無くなっていれば選び直してから送る() {
    let (mut e, fake) = ed_in_wezterm("ls -l\necho 2\n");
    // シェルの送り先を選んでおく
    keys(&mut e, "C-c C-s");
    typing(&mut e, 1, "shell\n");
    e.poll_term();
    assert_eq!(e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap().cand(0).text, "3  zsh");
    keys(&mut e, "RET");
    assert!(echo(&e).contains("シェルの送り先を WezTerm のペイン 3「zsh」にした"), "{}", echo(&e));
    // 今の行を送って実行する（フォーカスは残す）
    keys(&mut e, "C-c C-r");
    e.poll_term();
    assert_eq!(fake.take(), ["paste 3 \"ls -l\"", "raw 3 \"\\r\""]);
    assert_eq!(echo(&e), "今の行をシェル（WezTerm のペイン 3「zsh」）に送った");
    // ペインを閉じて、新しいペインを開いた
    fake.panes.lock().unwrap().retain(|p| p.id != "3");
    fake.panes.lock().unwrap().push(fake_term::pane("4", "bash"));
    keys(&mut e, "C-n C-c C-r");
    e.poll_term();
    let m = e.views[&1].mini.as_ref().expect("選び直す");
    assert!(m.prompt.contains("前のペインは無くなった"), "{}", m.prompt);
    keys(&mut e, "RET");
    e.poll_term();
    assert_eq!(fake.take(), ["paste 4 \"echo 2\"", "raw 4 \"\\r\""]);
}

#[test]
fn 端末の外や_ファイルでないバッファからは送らない() {
    let mut e = ed("x\n");
    e.term = crate::term::TermJobs::inline(fake_term::Fake::default().factory());
    keys(&mut e, "C-c C-r");
    assert!(echo(&e).contains("端末（WezTerm、tmux、Rex）の中ではない"), "{}", echo(&e));
    let (mut e, _) = ed_in_wezterm("x\n");
    keys(&mut e, "C-c C-a");
    assert!(echo(&e).starts_with("ファイルを開いているバッファではない"), "{}", echo(&e));
    // 自分のペインしか無い
    let (mut e, fake) = ed_in_wezterm("x\n");
    fake.panes.lock().unwrap().truncate(1);
    keys(&mut e, "C-c C-r");
    e.poll_term();
    assert!(echo(&e).starts_with("送り先にできるペインが WezTerm に無い"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// git（§5-7）
// ---------------------------------------------------------------------------

/// git のコマンドで、テスト用のリポジトリを操作する（利用者の git の設定は読まない）
fn git(t: &Tmp, args: &[&str], date: &str) {
    let cfg = t.path(".gitconfig-empty");
    if !cfg.exists() {
        std::fs::write(&cfg, "").unwrap();
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(t.path("repo"))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("git のコマンドが要る");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// `files` をコミットしたリポジトリ（`repo` の下）
fn repo(name: &str, files: &[(&str, &str)]) -> Tmp {
    let t = Tmp::new(name);
    std::fs::create_dir_all(t.path("repo")).unwrap();
    git(&t, &["init", "-q", "-b", "main"], "2026-12-01T10:00:00+09:00");
    for (f, text) in files {
        std::fs::write(t.path("repo").join(f), text).unwrap();
    }
    git(&t, &["add", "."], "2026-12-01T10:00:00+09:00");
    git(&t, &["commit", "-q", "-m", "最初"], "2026-12-01T10:00:00+09:00");
    t
}

/// git を使うエディタで、リポジトリのファイル `name` を開く（作業ツリーの内容は `text`。40 桁 × 10 行）
fn ed_git(t: &Tmp, name: &str, text: &str) -> Editor {
    let p = t.path("repo").join(name);
    std::fs::write(&p, text).unwrap();
    let mut e = ed("");
    e.git = crate::git::GitJobs::inline();
    e.resize(1, 40, 10);
    open(&mut e, &p);
    settle(&mut e);
    e
}

/// 裏の処理を済ませる（差分マーカーを作るまでの待ち時間も過ぎたことにする）
fn settle(e: &mut Editor) {
    // 編集を見た時刻を記録させてから、待ち時間を過ぎたことにする
    e.git_tick(std::time::Instant::now());
    for _ in 0..3 {
        e.poll_git();
        e.git_tick(std::time::Instant::now() + std::time::Duration::from_secs(1));
    }
    e.poll_git();
}

#[test]
fn 差分マーカーは_head_との差分を_anchor_に載せる() {
    let t = repo("git-marks", &[("a.txt", "1\n2\n3\n4\n5\n")]);
    // 2 行目を変え、3 行目の後ろに加え、末尾の 5 を消した
    let mut e = ed_git(&t, "a.txt", "1\nB\n3\nnew\n4\n");
    assert_eq!(&screen(&mut e)[..6], ["  1", "~ B", "  3", "+ new", "- 4", "  "]);
    // カーソルは、ガターの幅だけ右
    assert_eq!(e.render(1).unwrap().1, (2, 0));
    // 先頭に行を加えても、作り直す前から印は同じ行に付いたまま
    typing(&mut e, 1, "x\n");
    assert_eq!(&screen(&mut e)[..4], ["  x", "  1", "~ B", "  3"]);
    // 待ち時間の前は作り直さない
    e.git_tick(std::time::Instant::now());
    e.poll_git();
    assert_eq!(screen(&mut e)[0], "  x");
    settle(&mut e);
    assert_eq!(&screen(&mut e)[..3], ["+ x", "  1", "~ B"]);
    // 次 / 前の変更へ
    keys(&mut e, "M-< C-x v ]");
    assert_eq!(lc(&e).0, 2);
    // 続いている印（加えた new と、その後ろの消した印）は 1 つの変更
    keys(&mut e, "C-x v ]");
    assert_eq!(lc(&e).0, 4);
    keys(&mut e, "C-x v ]");
    assert_eq!(echo(&e), "これより後に変更は無い");
    keys(&mut e, "C-x v [");
    assert_eq!(lc(&e).0, 2);
}

#[test]
fn ガターの幅を引いた幅で折り返す() {
    let t = repo("git-wrap", &[("a.txt", "x\n")]);
    let mut e = ed_git(&t, "a.txt", "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ\n");
    e.resize(1, 24, 6);
    // 24 桁のうち 2 桁がガター。本文は 22 桁で、右端の 1 桁は折り返しの印
    let s = screen(&mut e);
    assert_eq!(s[0], "~ 0123456789abcdefghijk\\");
    assert_eq!(s[1], "  lmnopqrstuvwxyzABCDEF\\", "折り返した行には印を出さない");
    keys(&mut e, "C-e");
    assert_eq!(e.render(1).unwrap().1, (2 + 4, 2));
    // 狭い端末ではガターを出さない（本文に 20 桁を残す）
    e.resize(1, 22, 6);
    let w = e.gutter(1).width();
    e.resize(1, 21, 6);
    assert_eq!((w, e.gutter(1).width()), (2, 0));
}

#[test]
fn リポジトリの外ではガターを出さず_行番号は切り替えられる() {
    let t = Tmp::new("git-outside");
    let p = t.path("a.txt");
    std::fs::write(&p, "a\nb\n").unwrap();
    let mut e = ed("");
    e.git = crate::git::GitJobs::inline();
    e.resize(1, 40, 10);
    open(&mut e, &p);
    settle(&mut e);
    assert_eq!(screen(&mut e)[0], "a");
    keys(&mut e, "C-n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "display-line-numbers-mode\n");
    assert_eq!(&screen(&mut e)[..3], [" 1 a", " 2 b", " 3 "]);
    // ポイントの行の番号は目立たせる
    let (rows, cursor) = e.render(1).unwrap();
    assert_eq!((rows[1][0].style, rows[0][0].style, cursor), (style::GUTTER_CURRENT, style::GUTTER_NUMBER, (3, 1)));
    // *Messages* には出さない
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "*Messages*\n");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "display-line-numbers-mode\n");
    assert!(echo(&e).contains("には行番号を出さない"), "{}", echo(&e));
    assert_eq!(e.gutter(1).width(), 0);
}

#[test]
fn head_からの差分と_head_が変わったとき() {
    let t = repo("git-head", &[("a.txt", "1\n2\n")]);
    let mut e = ed_git(&t, "a.txt", "1\n2\n");
    keys(&mut e, "C-x v =");
    assert!(echo(&e).contains("a.txt は HEAD（"), "{}", echo(&e));
    keys(&mut e, "M-> RET");
    typing(&mut e, 1, "3");
    keys(&mut e, "C-x v =");
    let s = text(&e);
    assert!(s.starts_with("a.txt: HEAD（") && s.contains("\n+3\n"), "{s}");
    keys(&mut e, "q C-x C-s");
    settle(&mut e);
    assert_eq!(&screen(&mut e)[2..4], ["+ ", "+ 3"]);
    // 外でコミットした（フォーカスやフォルダの監視をきっかけに読み直す）
    git(&t, &["commit", "-q", "-am", "3 を加えた"], "2026-12-02T10:00:00+09:00");
    e.git_refresh_all();
    settle(&mut e);
    assert_eq!(&screen(&mut e)[2..4], ["  ", "  3"]);
    // リポジトリに無いファイル
    let mut e = ed_git(&t, "new.txt", "x\n");
    assert_eq!(screen(&mut e)[0], "  x", "印は出さないが、列はある");
    keys(&mut e, "C-x v =");
    assert!(echo(&e).contains("HEAD に無い"), "{}", echo(&e));
}

#[test]
fn ポイントの所の変更の塊を_head_に戻す() {
    let t = repo("revert-hunk", &[("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n")]);
    // 2 行目を変え、3 の後ろに加え、5 を消し、末尾の 8 を消した
    let now = "1\nB\n3\nnew\n4\n6\n7\n";
    let mut e = ed_git(&t, "a.txt", now);
    e.ext_start_now(vec![]);
    keys(&mut e, "M-< C-x v n");
    assert_eq!(echo(&e), "変更した行ではない");
    assert_eq!(text(&e), now);
    // 変えた行。1 回の undo で戻る
    keys(&mut e, "C-n C-x v n");
    assert_eq!(text(&e), "1\n2\n3\nnew\n4\n6\n7\n");
    assert_eq!(echo(&e), "変更を 1 か所、HEAD に戻した（未保存。C-/ で取り消し）");
    assert_eq!(lc(&e).0, 1);
    keys(&mut e, "C-/");
    assert_eq!(text(&e), now);
    // 加えた行
    keys(&mut e, "M-< C-n C-n C-n C-x v n");
    assert_eq!(text(&e), "1\nB\n3\n4\n6\n7\n");
    // 消した行（印は、その後ろの行に付く）
    keys(&mut e, "C-n C-x v n");
    assert_eq!(text(&e), "1\nB\n3\n4\n5\n6\n7\n");
    // 末尾の消した行（印は最後の行に付く）
    keys(&mut e, "M-> C-p C-x v n");
    assert_eq!(text(&e), "1\nB\n3\n4\n5\n6\n7\n8\n");
    // 保存はしていない
    assert_eq!(std::fs::read_to_string(t.path("repo").join("a.txt")).unwrap(), now);
}

#[test]
fn リージョンの中の変更をまとめて戻す() {
    let t = repo("revert-region", &[("a.txt", "1\n2\n3\n4\n5\n6\n7\n")]);
    let now = "1\nB\n3\nD\n5\nF\n7\n";
    let mut e = ed_git(&t, "a.txt", now);
    e.ext_start_now(vec![]);
    // 2 行目から、6 行目の先頭まで（6 行目は入らない）
    keys(&mut e, "M-< C-n C-SPC C-n C-n C-n C-n C-x v n");
    assert_eq!(text(&e), "1\n2\n3\n4\n5\nF\n7\n");
    assert!(echo(&e).starts_with("変更を 2 か所、HEAD に戻した"), "{}", echo(&e));
    // まとめて 1 回で取り消せる
    keys(&mut e, "C-/");
    assert_eq!(text(&e), now);
    keys(&mut e, "M-< C-SPC C-n C-x v n");
    assert_eq!(echo(&e), "リージョンの中に変更は無い");
}

#[test]
fn 重ねた差分の相手に戻す() {
    let t = repo("revert-overlay", &[("a.txt", "1\n2\n3\n")]);
    // 開いた時点で、HEAD から 2 行目が変わっている
    let mut e = ed_git(&t, "a.txt", "1\nB\n3\n");
    e.ext_start_now(vec![]);
    keys(&mut e, "M-< C-n C-k");
    typing(&mut e, 1, "C");
    keys(&mut e, "C-c C-d C-x v n");
    assert_eq!(text(&e), "1\nB\n3\n", "前回見た時点に戻る");
    assert!(echo(&e).starts_with("変更を 1 か所、前回見た時点に戻した"), "{}", echo(&e));
    // HEAD と比べて重ねていれば、HEAD に
    keys(&mut e, "C-u C-c C-d C-x v n");
    assert_eq!(text(&e), "1\n2\n3\n");
}

#[test]
fn 差分の画面から変更を戻す() {
    let t = Tmp::new("diff-revert");
    let old: String = (1..=30).map(|i| format!("line{i}\n")).collect();
    let (mut e, p) = opened(&t, "a.txt", &old);
    e.ext_start_now(vec![]);
    // line3 と line5 は 1 つの @@ に、line20 は別の @@ に入る
    let agent = old.replace("line3\n", "LINE3\n").replace("line5\n", "LINE5\n").replace("line20\n", "LINE20\nmore\n");
    std::fs::write(&p, &agent).unwrap();
    e.check_files();
    keys(&mut e, "C-x C-d");
    let line = |e: &Editor| text(e).lines().nth(lc(e).0).unwrap_or_default().to_string();
    let source = |e: &Editor| {
        let b = e.bufs.iter().find(|(_, x)| x.name == "a.txt").unwrap().1;
        b.buf.text()
    };
    // 文脈の行と、上の見出しでは戻さない
    keys(&mut e, "C-n");
    assert_eq!(line(&e), " line1");
    keys(&mut e, "u");
    assert_eq!(echo(&e), "変更の行ではない（n と p で変更へ移る）");
    keys(&mut e, "M-< u");
    assert_eq!(echo(&e), "変更の行ではない（n と p で変更へ移る）");
    assert_eq!(source(&e), agent);
    // + の行では、その変更だけ。次の変更へ移る
    keys(&mut e, "n C-n C-n C-n C-n");
    assert_eq!(line(&e), "+LINE3");
    keys(&mut e, "u");
    assert_eq!(source(&e), agent.replace("LINE3\n", "line3\n"));
    assert_eq!(e.cur(1).name, "*diff a.txt*");
    assert_eq!(line(&e), "-line5");
    assert!(!text(&e).contains("LINE3"), "{}", text(&e));
    assert!(echo(&e).starts_with("変更を 1 か所、元に戻した"), "{}", echo(&e));
    // @@ の行では、その下のすべて
    keys(&mut e, "g M-< n n");
    assert!(line(&e).starts_with("@@ "), "{}", line(&e));
    keys(&mut e, "u");
    assert_eq!(source(&e), old.replace("line5\n", "LINE5\n"));
    keys(&mut e, "M-< n u");
    assert_eq!(source(&e), old);
    assert_eq!(diff_body(&e), ["（変更は無い）"]);
    // 保存はしていない。元のファイルで、1 つずつ取り消せる
    assert_eq!(std::fs::read_to_string(&p).unwrap(), agent);
    keys(&mut e, "q C-/");
    assert_eq!(text(&e), old.replace("line5\n", "LINE5\n"));
}

#[test]
fn 古い差分とコミットの差分からは戻さない() {
    let t = repo("revert-stale", &[("a.txt", "1\n2\n3\n")]);
    let mut e = ed_git(&t, "a.txt", "1\nB\n3\n");
    e.ext_start_now(vec![]);
    let src = e.views[&1].buf;
    keys(&mut e, "C-x v =");
    e.bufs.get_mut(&src).unwrap().buf.edit(0..0, "x\n");
    keys(&mut e, "C-n C-n u");
    assert_eq!(echo(&e), "差分を作った後にバッファが変わった（g で作り直す）");
    assert_eq!(e.bufs[&src].buf.text(), "x\n1\nB\n3\n");
    // 読み取り専用のバッファは変えない
    keys(&mut e, "g");
    e.bufs.get_mut(&src).unwrap().read_only = true;
    keys(&mut e, "M-< n u");
    assert!(echo(&e).contains("読み取り専用"), "{}", echo(&e));
    assert_eq!(e.bufs[&src].buf.text(), "x\n1\nB\n3\n");
    // コミットの差分
    keys(&mut e, "q C-x v l");
    settle(&mut e);
    keys(&mut e, "RET");
    settle(&mut e);
    assert!(text(&e).contains("\n+2\n"), "{}", text(&e));
    keys(&mut e, "u");
    assert_eq!(echo(&e), "コミットの差分からは、元に戻せない");
}

#[test]
fn 変更の塊を拡張から読んで戻す() {
    let t = repo("changes-ext", &[("a.txt", "1\n2\n3\n4\n")]);
    let mut e = ed_git(&t, "a.txt", "1\nB\n3\n4\nadd");
    e.ext_start_now(vec![]);
    let q = "(map (lambda (c) (list (change-kind c) (change-first-line c) (change-last-line c) (change-start c) (change-end c) (change-old-text c))) (buffer-changes (current-buffer) 'head))";
    assert_eq!(eval(&mut e, q), r#"((changed 2 2 2 4 "2\n") (added 5 5 8 11 ""))"#);
    assert_eq!(eval(&mut e, "(length (buffer-changes (current-buffer) 'reviewed))"), "0");
    assert!(eval(&mut e, "(buffer-changes (current-buffer) 'x)").contains("変更の相手は"));
    // 読んだ後に変わったら、戻さない
    let stale =
        "(let ([cs (buffer-changes (current-buffer) 'head)]) (goto-char! 0) (insert! \"x\") (change-revert! cs))";
    assert!(eval(&mut e, stale).contains("その間に a.txt が変わった"), "{}", echo(&e));
    assert_eq!(text(&e), "x1\nB\n3\n4\nadd");
    eval(&mut e, "(change-revert! (buffer-changes (current-buffer) 'head))");
    assert_eq!(text(&e), "1\n2\n3\n4\n");
}

#[test]
fn 履歴は改名をたどり_コミットの変更を見せる() {
    let t = repo("git-log", &[("old.txt", "a\nb\nc\n")]);
    std::fs::write(t.path("repo").join("old.txt"), "a\nB\nc\n").unwrap();
    git(&t, &["commit", "-q", "-am", "b を変えた"], "2026-12-02T10:00:00+09:00");
    git(&t, &["mv", "old.txt", "new.txt"], "2026-12-03T10:00:00+09:00");
    git(&t, &["commit", "-q", "-m", "名前を変えた"], "2026-12-03T10:00:00+09:00");
    let mut e = ed_git(&t, "new.txt", "a\nB\nc\n");
    keys(&mut e, "C-x v l");
    e.poll_git();
    assert_eq!(e.cur(1).name, "*log new.txt*");
    let s = text(&e);
    let s: Vec<&str> = s.lines().collect();
    assert_eq!(s[0], "new.txt の履歴（新しい順。3 件）");
    assert!(s[3].ends_with(" 2026-12-03 Tester     名前を変えた（old.txt から改名）"), "{s:?}");
    assert!(s[4].ends_with(" 2026-12-02 Tester     b を変えた"), "{s:?}");
    assert_eq!(lc(&e).0, 3, "最初のコミットの行");
    // 2 つ目のコミットの変更
    keys(&mut e, "n RET");
    e.poll_git();
    let text = text(&e);
    assert!(text.contains("    b を変えた\n"), "{text}");
    assert!(text.contains("--- old.txt（") && text.contains("+++ old.txt（"), "{text}");
    assert!(text.contains("-b\n+B\n"), "{text}");
    keys(&mut e, "RET");
    assert_eq!(echo(&e), "コミットの差分からは、元のバッファへ移れない");
    // q で履歴へ、もう一度 q で元のバッファへ
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "*log new.txt*");
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "new.txt");
}

#[test]
fn blame_の列は_いまの行に合わせる() {
    let t = repo("git-blame", &[("a.txt", "a\nb\nc\n")]);
    std::fs::write(t.path("repo").join("a.txt"), "a\nB\nc\n").unwrap();
    git(&t, &["commit", "-q", "-am", "b を変えた"], "2026-12-02T10:00:00+09:00");
    // 先頭に 1 行加えた
    let mut e = ed_git(&t, "a.txt", "x\na\nB\nc\n");
    e.resize(1, 60, 10);
    keys(&mut e, "C-x v g");
    e.poll_git();
    let s = screen(&mut e);
    assert!(s[0].starts_with("未コミット") && s[0].ends_with("+ x"), "{s:?}");
    assert!(s[1].contains(" 2026-12-01 Tester ") && s[1].ends_with("  a"), "{s:?}");
    assert!(s[2].contains(" 2026-12-02 Tester ") && s[2].ends_with("  B"), "{s:?}");
    assert!(s[3].contains(" 2026-12-01 Tester "), "{s:?}");
    assert_eq!(s[4].trim(), "", "末尾の改行の後ろには出さない");
    // blame のある行から履歴を開くと、そのコミットの行へ
    keys(&mut e, "C-n C-n C-x v l");
    e.poll_git();
    assert_eq!(lc(&e).0, 3);
    keys(&mut e, "q C-x v g");
    assert!(!screen(&mut e)[1].contains("Tester"));
}

// ---------------------------------------------------------------------------
// 差分をファイルの中に重ねる表示（§5-3 の 2）
// ---------------------------------------------------------------------------

/// 重ねた差分の背景のスタイル（画面の行ごと。本文の最初のスパンの）
fn line_styles(e: &mut Editor) -> Vec<u8> {
    let (rows, _) = e.render(1).unwrap();
    let h = e.views[&1].text_rows();
    // ガターの style は飛ばして、本文の style を見る
    let skip = |s: &u8| !matches!(*s, style::TEXT | style::GUTTER | style::GUTTER_NUMBER | style::GUTTER_CURRENT);
    rows[..h].iter().map(|r| r.iter().map(|s| s.style).find(skip).unwrap_or(style::TEXT)).collect()
}

#[test]
fn 前回見た時点からの差分を重ねる() {
    let t = Tmp::new("overlay-reviewed");
    let (mut e, p) = opened(&t, "a.txt", "one\ntwo\nthree\nfour\n");
    e.resize(1, 40, 10);
    keys(&mut e, "C-c C-d");
    assert!(echo(&e).contains("前回見た時点（開いた時点）からの差分を重ねた"), "{}", echo(&e));
    assert!(echo(&e).contains("いまは変更が無い"), "{}", echo(&e));
    settle(&mut e);
    // 印の列が出る（git のリポジトリの外でも）
    assert_eq!(&screen_trim(&mut e)[..2], ["  one", "  two"]);
    assert!(mode_line(&mut e).contains("[差分: 前回見た時点]"));
    e.resize(1, 40, 10);
    // エージェントが書き換えた（two を変え、four を消し、five を加えた）
    std::fs::write(&p, "one\nTWO\nthree\nfive\n").unwrap();
    e.check_files();
    settle(&mut e);
    assert_eq!(&screen_trim(&mut e)[..8], ["  one", "- two", "+ TWO", "  three", "- four", "+ five", "", ""]);
    let st = line_styles(&mut e);
    assert_eq!(
        st[..6],
        [style::TEXT, style::REMOVED_LINE, style::ADDED_LINE, style::TEXT, style::REMOVED_LINE, style::ADDED_LINE]
    );
    // ポイントは挟んだ行に入らない（C-n は飛び越す。カーソルは挟んだ行の分だけ下）
    keys(&mut e, "M-< C-n");
    assert_eq!(lc(&e).0, 1);
    assert_eq!(e.render(1).unwrap().1, (2, 2));
    // 次 / 前の変更は、重ねた差分の塊
    keys(&mut e, "M-< C-x v ]");
    assert_eq!(lc(&e).0, 1);
    keys(&mut e, "C-x v ]");
    assert_eq!(lc(&e).0, 3);
    // 編集すると、少したってから作り直す（それまでは Anchor の上の印がついてくる）
    keys(&mut e, "M-<");
    typing(&mut e, 1, "zero\n");
    assert_eq!(&screen_trim(&mut e)[..3], ["  zero", "  one", "- two"]);
    settle(&mut e);
    assert_eq!(&screen_trim(&mut e)[..3], ["+ zero", "  one", "- two"]);
    // 確認済みにすれば、差分は消える
    keys(&mut e, "C-x C-d r q");
    settle(&mut e);
    assert_eq!(&screen_trim(&mut e)[..3], ["  zero", "  one", "  TWO"]);
    // もう一度 C-c C-d で消す（列も消える）
    keys(&mut e, "C-c C-d");
    assert!(echo(&e).contains("差分を重ねるのをやめた"), "{}", echo(&e));
    assert_eq!(screen_trim(&mut e)[0], "zero");
    assert!(!mode_line(&mut e).contains("[差分:"));
}

/// 画面の行ごとの、`st` のスタイルの所の文字（つながっていないものは | で区切る）
fn styled(e: &mut Editor, st: u8) -> Vec<String> {
    let (rows, _) = e.render(1).unwrap();
    let pick = |r: &Vec<syake_protocol::msg::Span>| {
        r.iter().filter(|s| s.style == st).map(|s| s.text.clone()).collect::<Vec<_>>().join("|")
    };
    rows.iter().map(pick).filter(|s| !s.is_empty()).collect()
}

#[test]
fn 変えた行の中の変わった語を濃くする() {
    let t = Tmp::new("diff-refine");
    let old = "let count = foo(a);\nsame\n変更の印を見せる\ntwo\n";
    let (mut e, p) = opened(&t, "a.txt", old);
    e.resize(1, 60, 24);
    std::fs::write(&p, "let total = foo(a, b);\nsame\n変更の色を見せる\nXYZ\n").unwrap();
    e.check_files();
    let added = ["total|, b", "色"];
    let removed = ["count", "印"];
    // 重ねた差分。大半が変わった行（two）は濃くしない
    keys(&mut e, "C-c C-d");
    settle(&mut e);
    assert_eq!(styled(&mut e, style::ADDED_WORD), added);
    assert_eq!(styled(&mut e, style::REMOVED_WORD), removed);
    assert_eq!(&screen_trim(&mut e)[..2], ["- let count = foo(a);", "+ let total = foo(a, b);"]);
    // 作り直す前でも、前に打った分だけずれる
    keys(&mut e, "M-<");
    typing(&mut e, 1, "xx");
    assert_eq!(styled(&mut e, style::ADDED_WORD), added);
    keys(&mut e, "C-/");
    settle(&mut e);
    // 差分の画面
    keys(&mut e, "C-x C-d");
    assert_eq!(styled(&mut e, style::ADDED_WORD), added);
    assert_eq!(styled(&mut e, style::REMOVED_WORD), removed);
    // 止める
    e.global.diff_refine = false;
    assert_eq!(styled(&mut e, style::ADDED_WORD), [""; 0]);
    keys(&mut e, "q");
    assert_eq!(styled(&mut e, style::REMOVED_WORD), [""; 0]);
    assert!(styled(&mut e, style::REMOVED_LINE)[0].starts_with("let count = foo(a);"));
}

#[test]
fn 末尾と折り返しと_head_からの差分を重ねる() {
    let long = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ";
    let many: String = (1..=20).map(|i| format!("old{i}\n")).collect();
    let t = repo("overlay-head", &[("a.txt", "1\n2\n3\n"), ("b.txt", &format!("{long}\nx\n")), ("c.txt", &many)]);
    // 末尾の行を消した（最後の空の行の前に挟む）
    let mut e = ed_git(&t, "a.txt", "1\n2\n");
    assert!(e.diff_overlay_mode(1, false).is_ok());
    // HEAD に替える（C-u C-c C-d）。モードラインに相手を出す
    keys(&mut e, "C-u C-c C-d");
    assert!(echo(&e).contains("HEAD（"), "{}", echo(&e));
    settle(&mut e);
    assert_eq!(&screen_trim(&mut e)[..4], ["  1", "  2", "- 3", ""]);
    assert!(mode_line(&mut e).contains("[差分: HEAD]"));
    e.resize(1, 40, 10);
    // もう一度 C-u C-c C-d で消す。git の差分マーカーに戻る
    keys(&mut e, "C-u C-c C-d");
    assert_eq!(&screen_trim(&mut e)[..3], ["  1", "- 2", ""], "末尾を消した印は最後の行に付く（手順 4）");

    // 消した長い行は折り返す（印は最初の画面の行だけ）
    let p = t.path("repo").join("b.txt");
    std::fs::write(&p, "x\n").unwrap();
    open(&mut e, &p);
    e.resize(1, 24, 6);
    settle(&mut e);
    keys(&mut e, "C-u C-c C-d");
    settle(&mut e);
    let s = screen_trim(&mut e);
    assert_eq!(&s[..3], ["- 0123456789abcdefghijk\\", "  lmnopqrstuvwxyzABCDEF\\", "  GHIJ"]);
    assert_eq!(s[3], "  x");
    assert_eq!(e.render(1).unwrap().1, (2, 3), "カーソルは挟んだ行の下");

    // 挟んだ行が画面より多くても、ポイントの行は画面に入る
    let p = t.path("repo").join("c.txt");
    std::fs::write(&p, "new\n").unwrap();
    open(&mut e, &p);
    settle(&mut e);
    keys(&mut e, "C-u C-c C-d");
    settle(&mut e);
    keys(&mut e, "M-<");
    let (_, (_, y)) = e.render(1).unwrap();
    let s = screen_trim(&mut e);
    assert_eq!(s[y as usize], "+ new", "{s:?}");
    // 画面の行で下へスクロールすると、挟んだ行も 1 行ずつ数える
    keys(&mut e, "M->");
    assert!(screen_trim(&mut e).iter().any(|l| l == "- old20"));
}

#[test]
fn 差分を重ねるのはファイルと_scratch_だけ() {
    let mut e = ed("x");
    keys(&mut e, "C-c C-d");
    assert!(echo(&e).contains("には差分を重ねない"), "{}", echo(&e));
    let t = Tmp::new("overlay-nogit");
    let (mut e, _) = opened(&t, "a.txt", "x\n");
    keys(&mut e, "C-u C-c C-d");
    assert!(echo(&e).contains("にはファイルが無い") || echo(&e).contains("リポジトリの中に無い"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// ファイラー（§5-8）
// ---------------------------------------------------------------------------

#[test]
fn ファイラーをクライアントに頼み_選んだファイルを開く() {
    let t = Tmp::new("filer");
    let (mut e, p) = opened(&t, "a.txt", "aaa\n");
    let b = t.path("b.txt");
    let c = t.path("c.txt");
    std::fs::write(&b, "bbb\n").unwrap();
    std::fs::write(&c, "ccc\n").unwrap();
    // いまのファイルから始める
    keys(&mut e, "C-x d");
    let reqs = std::mem::take(&mut e.filer_requests);
    assert_eq!(reqs.len(), 1);
    assert_eq!((reqs[0].0, &reqs[0].1.program, &reqs[0].1.start), (1, &"yazi".to_string(), &p));
    // 終わるまでは、もう一度は頼まない
    keys(&mut e, "C-x d");
    assert_eq!(echo(&e), "ファイラーはもう動いている");
    assert!(e.filer_requests.is_empty());
    // 選んだファイルをすべて開き、最後のものを見せる
    e.filer_done(1, vec![b.display().to_string(), c.display().to_string()], None);
    assert_eq!(text(&e), "ccc\n");
    assert_eq!(echo(&e), "2 個のファイルを開いた（C-x b で切り替える）");
    assert!(e.buffer_by_name("b.txt").is_some());
    // 何も選ばなかった
    keys(&mut e, "C-x d");
    e.filer_done(1, vec![], None);
    assert_eq!(echo(&e), "ファイルを選ばなかった");
    assert_eq!(text(&e), "ccc\n");
    // 起動できなかった
    keys(&mut e, "C-x d");
    e.filer_done(1, vec![], Some("yazi が見つからない（PATH に無い）".into()));
    assert!(echo(&e).starts_with("ファイラーを起動できない: yazi が見つからない"), "{}", echo(&e));
    // フォルダを 1 つだけ選んだら、そのフォルダで開き直す
    keys(&mut e, "C-x d");
    e.filer_requests.clear();
    let dir = t.path("sub");
    std::fs::create_dir_all(&dir).unwrap();
    e.filer_done(1, vec![dir.display().to_string()], None);
    assert_eq!(e.filer_requests.pop().unwrap().1.start, dir);
    // ほかのファイルと一緒に選んだフォルダは開かない
    e.filer_done(1, vec![dir.display().to_string(), b.display().to_string()], None);
    assert!(echo(&e).contains("1 個のファイルを開いた"), "{}", echo(&e));
    assert_eq!(text(&e), "bbb\n");
    // C-u ならプロジェクトのルートから。ファイルの無いバッファなら既定のディレクトリから
    e.project = Some(t.path("root"));
    keys(&mut e, "C-u C-x d");
    assert_eq!(e.filer_requests.pop().unwrap().1.start, t.path("root"));
    e.filer_done(1, vec![], None);
    let tb = e.buffer_by_name("t").unwrap();
    e.switch_to(1, tb);
    keys(&mut e, "C-x d");
    assert!(e.filer_requests.pop().unwrap().1.start.is_dir());
}

#[test]
fn ファイル名の入力でフォルダを決めたら_そこからファイラーを出す() {
    let t = Tmp::new("filer-dir");
    std::fs::create_dir_all(t.path("sub")).unwrap();
    std::fs::write(t.path("sub/in.txt"), "in\n").unwrap();
    let mut e = ed("");
    e.default_dir = t.0.clone();
    // 候補のフォルダを選んだ RET では中へ進むだけ。もう一度の RET で、そのフォルダに決める
    keys(&mut e, "C-x C-f");
    typing(&mut e, 1, "su");
    keys(&mut e, "RET");
    assert!(e.filer_requests.is_empty());
    keys(&mut e, "RET");
    assert!(e.views[&1].mini.is_none());
    let (id, req) = e.filer_requests.pop().expect("ファイラーを頼む");
    assert_eq!((id, req.program.as_str()), (1, "yazi"));
    assert!(req.start.is_absolute() && same_place(&req.start, &t.path("sub")), "{}", req.start.display());
    e.filer_done(1, vec![t.path("sub/in.txt").display().to_string()], None);
    assert_eq!(text(&e), "in\n");
    // 最後の / が無くても、M-RET で入力そのもので決められる
    keys(&mut e, "C-x C-f");
    let sub = super::files::path_text(&t.path("sub"), '/');
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &sub);
    keys(&mut e, "M-RET");
    assert!(same_place(&e.filer_requests.pop().unwrap().1.start, &t.path("sub")));
    e.filer_done(1, vec![], None);
    // ほかのウィンドウで開く形では、選んだファイルをそちらに出す
    let old = text(&e);
    keys(&mut e, "C-x 4 f");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{sub}/"));
    keys(&mut e, "RET");
    assert_eq!(e.filer_requests.len(), 1);
    e.filer_requests.clear();
    std::fs::write(t.path("sub/b.txt"), "b\n").unwrap();
    e.filer_done(1, vec![t.path("sub/b.txt").display().to_string()], None);
    assert_eq!(text(&e), "b\n");
    keys(&mut e, "C-x o");
    assert_eq!(text(&e), old, "元のウィンドウはそのまま");
    // 無いフォルダなら、これまでどおり
    keys(&mut e, "C-x C-f");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{sub}/nai"));
    keys(&mut e, "RET");
    assert!(e.filer_requests.is_empty());
    assert_eq!(e.cur(1).name, "nai");
    // ファイラーを使えなければ、理由を知らせる
    e.global.filer_program = String::new();
    keys(&mut e, "C-x C-f");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{sub}/"));
    keys(&mut e, "RET");
    assert!(echo(&e).starts_with("ファイラーが設定されていない"), "{}", echo(&e));
}

/// 同じ場所を指すパス（区切りと、最後の区切りの有無は問わない）
fn same_place(a: &Path, b: &Path) -> bool {
    a.components().eq(b.components())
}

/// クライアントが入っている端末（ビュー 1 の環境変数）を差し替える
fn in_terminal(e: &mut Editor, env: &[(&str, &str)]) {
    e.views.get_mut(&1).expect("ある").term.env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
}

#[test]
fn ファイラーを端末のペインに出す() {
    // 同梱の拡張（syake/filer）が、端末ごとに出し方を決める（init.scm は空）
    let (mut e, _t) = ext_ed("x\n", "");
    e.filer_jobs.record();
    // 端末の中にいなければ、これまでどおりクライアントに端末を明け渡してもらう
    keys(&mut e, "C-x d");
    assert_eq!(e.filer_requests.len(), 1, "クライアントに頼む");
    assert!(e.filer_jobs.recorded().is_empty());
    e.filer_requests.clear();
    e.filer_done(1, vec![], None);
    // tmux: フローティングのポップアップ。コマンドが終わるまで待つ
    in_terminal(&mut e, &[("TERM_PROGRAM", "tmux"), ("TMUX", "/tmp/tmux-1/default,7,0"), ("TMUX_PANE", "%3")]);
    keys(&mut e, "C-x d");
    assert!(e.filer_requests.is_empty(), "端末のペインに出すので、クライアントには頼まない");
    let reqs = e.filer_jobs.recorded();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0].1;
    assert_eq!(reqs[0].0, 1);
    assert_eq!(req.wait, crate::filer::Wait::Exit);
    assert_eq!(&req.command[..3], ["tmux", "display-popup", "-E"]);
    assert_eq!(req.kind, Some(syake_term::Kind::Tmux));
    assert_eq!(req.env.get("TMUX_PANE").map(String::as_str), Some("%3"), "クライアントの端末の環境変数を渡す");
    // ポップアップのコマンドは sh が読むので、語ごとに囲む
    let line = req.command.last().expect("コマンドの行");
    assert!(line.starts_with("'yazi' '--chooser-file' "), "{line}");
    assert!(line.contains(&syake_term::sh_quote(&req.chooser.display().to_string())), "{line}");
    assert!(!req.chooser.exists(), "動かさないので、一時ファイルは残さない");
    e.filer_done(1, vec![], None);
    // WezTerm: 上のペイン（エディタのペインを縦長にして使うので）。split-pane はすぐ終わるので、そのペインが閉じるまで待つ
    in_terminal(&mut e, &[("TERM_PROGRAM", "WezTerm"), ("WEZTERM_PANE", "3")]);
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    let req = &reqs[0].1;
    assert_eq!(req.wait, crate::filer::Wait::Pane);
    assert_eq!(req.kind, Some(syake_term::Kind::WezTerm));
    assert_eq!(&req.command[..4], ["wezterm", "cli", "split-pane", "--top"]);
    let tail = &req.command[req.command.len() - 4..];
    assert_eq!(tail[0], "yazi");
    assert_eq!(tail[1], "--chooser-file");
    assert_eq!(tail[2], req.chooser.display().to_string());
    e.filer_done(1, vec![], None);
    // Rex: フローティングのレイヤー（rex api call session.new_layer）。結果の JSON のブロックが閉じるまで待つ
    in_terminal(&mut e, &[("TERM_PROGRAM", "Rex"), ("REX_BLOCK", "b1"), ("REX_SERVER", "local")]);
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    let req = &reqs[0].1;
    assert_eq!(req.wait, crate::filer::Wait::Pane);
    assert_eq!(req.kind, Some(syake_term::Kind::Rex));
    assert_eq!(&req.command[..6], ["rex", "api", "call", "-s", "b1", "session.new_layer"]);
    let v: serde_json::Value = serde_json::from_str(&req.command[6]).expect("JSON");
    let bounds: Vec<f64> = v["bounds"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    assert_eq!(bounds.len(), 4);
    assert!((bounds[2] - 0.9).abs() < 1e-9 && (bounds[0] - 0.05).abs() < 1e-9, "真ん中に 90%: {bounds:?}");
    assert_eq!(v["focus"], true);
    let block = &v["layout"]["block"];
    assert_eq!(block["flavor"], "com.superlogical.terminal.shell");
    let opts = &block["options"];
    assert_eq!(opts["shell"], "none");
    let cmd: Vec<&str> = opts["command"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(&cmd[..3], ["yazi", "--chooser-file", &req.chooser.display().to_string()]);
    assert_eq!(opts["cwd"].as_str(), Some(req.cwd.to_str().unwrap()));
    // Rex のサーバーの PATH は短いことがあるので、バックエンドの PATH を写す
    assert_eq!(opts["env"]["PATH"].as_str(), std::env::var("PATH").ok().as_deref());
    e.filer_done(1, vec![], None);
    // 大きさは set-filer-float-size! で変えられる（割合でなければ 90%）
    e.ext_eval(1, r#"(require "syake/filer") (set-filer-float-size! "60%" "80")"#.into());
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    let v: serde_json::Value = serde_json::from_str(&reqs[0].1.command[6]).expect("JSON");
    let bounds: Vec<f64> = v["bounds"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    assert!((bounds[2] - 0.6).abs() < 1e-9 && (bounds[3] - 0.9).abs() < 1e-9, "{bounds:?}");
    assert!((bounds[0] - 0.2).abs() < 1e-9 && (bounds[1] - 0.05).abs() < 1e-9, "{bounds:?}");
    e.filer_done(1, vec![], None);
    // (set-filer-rex-float! #f) なら、上に分けたブロック。自分のブロックを起点にする（-b は --split と一緒でないと使えない）
    e.ext_eval(1, r#"(set-filer-rex-float! #f)"#.into());
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    let req = &reqs[0].1;
    assert_eq!(req.wait, crate::filer::Wait::Exit);
    assert_eq!(
        &req.command[..4],
        ["rex", "run", "--wait", "--json"],
        "作ったブロックを先に出させる（C-g で閉じるため）"
    );
    let pos = |a: &str| req.command.iter().position(|x| x == a);
    assert_eq!(pos("--split").map(|i| req.command[i + 1].clone()), Some("above".to_string()), "{:?}", req.command);
    assert!(pos("--ratio").is_some(), "{:?}", req.command);
    assert_eq!(pos("-b").map(|i| req.command[i + 1].clone()), Some("b1".to_string()), "{:?}", req.command);
    // Rex のサーバーの PATH は短いことがあるので、バックエンドの PATH を写す
    assert_eq!(pos("--env").map(|i| req.command[i + 1].clone()), Some("PATH".to_string()), "{:?}", req.command);
    e.filer_done(1, vec![], None);
    // 分ける向きは set-filer-split-direction! で変えられる
    e.ext_eval(1, r#"(require "syake/filer") (set-filer-split-direction! "right")"#.into());
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    let req = &reqs[0].1;
    let pos = |a: &str| req.command.iter().position(|x| x == a);
    assert_eq!(pos("--split").map(|i| req.command[i + 1].clone()), Some("right".to_string()), "{:?}", req.command);
    e.filer_done(1, vec![], None);
    in_terminal(&mut e, &[("TERM_PROGRAM", "WezTerm"), ("WEZTERM_PANE", "3")]);
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    assert_eq!(&reqs[0].1.command[..4], ["wezterm", "cli", "split-pane", "--right"]);
    e.filer_done(1, vec![], None);
    // 知らない向きはエラーにして、変えない
    e.ext_eval(1, r#"(set-filer-split-direction! "up")"#.into());
    keys(&mut e, "C-x d");
    let reqs = e.filer_jobs.recorded();
    assert_eq!(&reqs[0].1.command[..4], ["wezterm", "cli", "split-pane", "--right"]);
    e.filer_done(1, vec![], None);
}

#[test]
fn ファイラーの出し方を拡張で変えられる() {
    // 自分の端末（ここでは kitty）の出し方を init.scm で書く
    let scm = r#"
      (set-filer-launcher!
        (lambda (program start chooser dir)
          (if (equal? (term-env "KITTY_WINDOW_ID") "7")
              (filer-run (list "kitty" "@" "launch" "--type=overlay" "--cwd" dir program "--chooser-file" chooser start))
              #f)))
    "#;
    let (mut e, _t) = ext_ed("x\n", scm);
    e.filer_jobs.record();
    in_terminal(&mut e, &[("KITTY_WINDOW_ID", "7")]);
    keys(&mut e, "C-x d");
    assert!(e.filer_requests.is_empty());
    let reqs = e.filer_jobs.recorded();
    assert_eq!(&reqs[0].1.command[..4], ["kitty", "@", "launch", "--type=overlay"]);
    assert_eq!(reqs[0].1.kind, None, "知らない端末なので、ペインは待てない");
    e.filer_done(1, vec![], None);
    // 何も頼まなければ、端末を明け渡す形になる
    in_terminal(&mut e, &[]);
    keys(&mut e, "C-x d");
    assert_eq!(e.filer_requests.len(), 1);
    assert!(e.filer_jobs.recorded().is_empty());
    e.filer_requests.clear();
    e.filer_done(1, vec![], None);
    // #f にすれば、端末の中にいても明け渡す
    e.ext_eval(1, "(set-filer-launcher! #f)".into());
    in_terminal(&mut e, &[("TERM_PROGRAM", "tmux"), ("TMUX", "/tmp/s,1,0"), ("TMUX_PANE", "%1")]);
    keys(&mut e, "C-x d");
    assert_eq!(e.filer_requests.len(), 1, "組み込みの出し方に戻る");
    assert!(e.filer_jobs.recorded().is_empty());
    e.filer_requests.clear();
    e.filer_done(1, vec![], None);
    // filer-run は、出し方を決める関数の中でだけ使える
    e.ext_eval(1, "(filer-run (list \"yazi\"))".into());
    assert!(echo(&e).contains("set-filer-launcher!"), "{}", echo(&e));
    // 関数がエラーになったら、知らせて明け渡す
    e.ext_eval(1, "(set-filer-launcher! (lambda (p s c d) (car '())))".into());
    keys(&mut e, "C-x d");
    assert!(echo(&e).starts_with("ファイラーの出し方の関数のエラー"), "{}", echo(&e));
    assert_eq!(e.filer_requests.len(), 1);
}

// ---------------------------------------------------------------------------
// LSP（§10-3 の 7）と信頼（§5-10）
// ---------------------------------------------------------------------------

/// 偽の LSP サーバー。送られた変更を自分のテキストに当て、`ERR` と `WARN` のある所に診断を返す。
/// テキストに `CRASH` があれば終わる
mod fake_lsp {
    use std::collections::BTreeMap;
    use std::io::BufReader;
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::lsp::{read_message, write_message};

    #[derive(Clone, Default)]
    pub struct Shared {
        /// URI ごとのテキスト
        pub docs: Arc<Mutex<BTreeMap<String, String>>>,
        /// 受け取ったメソッド
        pub methods: Arc<Mutex<Vec<String>>>,
        /// 起動した回数
        pub starts: Arc<Mutex<usize>>,
        /// `outside` の定義として返すファイル（ルートの外）
        pub outside: Arc<Mutex<Option<String>>>,
        /// 開いた文書の languageId（開いた順）
        pub langs: Arc<Mutex<Vec<String>>>,
        /// 診断の返し方。0 は送る（push）だけ、1 は問い合わせ（pull）だけ、2 は両方（push は ERR、pull は WARN）
        pub diag_mode: Arc<Mutex<u8>>,
        /// この回数だけ、問い合わせ（pull）の診断を取り消す（ServerCancelled）
        pub cancel_pulls: Arc<Mutex<u32>>,
    }

    impl Shared {
        pub fn text(&self) -> Option<String> {
            self.docs.lock().unwrap().values().next().cloned()
        }
        pub fn got(&self, m: &str) -> bool {
            self.methods.lock().unwrap().iter().any(|x| x == m)
        }
    }

    /// 行の中の桁（バイト）を、LSP の桁にする
    fn col(line: &str, byte: usize, utf8: bool) -> usize {
        if utf8 { byte } else { line[..byte].encode_utf16().count() }
    }

    /// LSP の位置を、テキストのバイトのオフセットにする
    fn off(text: &str, pos: &Value, utf8: bool) -> usize {
        let line = pos["line"].as_u64().unwrap() as usize;
        let ch = pos["character"].as_u64().unwrap() as usize;
        let start: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
        let rest = &text[start..];
        let l = rest.split('\n').next().unwrap();
        if utf8 {
            return start + ch.min(l.len());
        }
        let mut units = 0;
        for (i, c) in l.char_indices() {
            if units >= ch {
                return start + i;
            }
            units += c.len_utf16();
        }
        start + l.len()
    }

    fn diags(text: &str, utf8: bool) -> Value {
        diags_of(text, utf8, &["ERR", "WARN"])
    }

    fn diags_of(text: &str, utf8: bool, words: &[&str]) -> Value {
        let mut out = Vec::new();
        for (i, l) in text.split('\n').enumerate() {
            for (word, sev) in [("ERR", 1), ("WARN", 2)].into_iter().filter(|(w, _)| words.contains(w)) {
                for (at, _) in l.match_indices(word) {
                    out.push(json!({
                        "range": { "start": { "line": i, "character": col(l, at, utf8) },
                                   "end": { "line": i, "character": col(l, at + word.len(), utf8) } },
                        "severity": sev, "source": "fake", "message": format!("{word} があった（{} 行目）", i + 1)
                    }));
                }
            }
        }
        Value::Array(out)
    }

    /// 補完の候補（決まった 4 つ。範囲は単語の始まりからポイントまで）
    fn completion(text: &str, pos: &Value, utf8: bool) -> Value {
        let at = off(text, pos, utf8);
        let line = pos["line"].as_u64().unwrap();
        let ls = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let l = &text[ls..];
        let ws = text[ls..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
            .last()
            .map_or(at, |(i, _)| ls + i);
        let range = json!({ "start": { "line": line, "character": col(l, ws - ls, utf8) },
                            "end": { "line": line, "character": col(l, at - ls, utf8) } });
        json!({ "isIncomplete": false, "items": [
            { "label": "push", "kind": 2, "labelDetails": { "detail": "(…)", "description": "fn(&mut self, T)" },
              "insertTextFormat": 2, "textEdit": { "range": range, "newText": "push(${1:value})$0" } },
            { "label": "pop", "kind": 2, "detail": "fn(&mut self) -> Option<T>", "insertText": "pop()" },
            { "label": "print_all", "kind": 3, "textEdit": { "range": range, "newText": "print_all" },
              "additionalTextEdits": [{ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                                        "newText": "use fake::print_all;\n" }] },
            { "label": "日本語", "kind": 6, "textEdit": { "range": range, "newText": "日本語" } },
            { "label": "HashMap", "kind": 22, "sortText": "zz", "labelDetails": { "description": "std::collections::HashMap" },
              "textEdit": { "range": range, "newText": "HashMap" }, "data": { "imports": ["std::collections::HashMap"] } }
        ]})
    }

    /// 位置の単語（識別子）
    fn word_at(text: &str, at: usize) -> Option<String> {
        let is = |c: char| c.is_alphanumeric() || c == '_';
        let s = text[..at].char_indices().rev().take_while(|(_, c)| is(*c)).last().map_or(at, |(i, _)| i);
        let e = text[at..].char_indices().find(|(_, c)| !is(*c)).map_or(text.len(), |(i, _)| at + i);
        (s < e).then(|| text[s..e].to_string())
    }

    /// テキストの中のバイトの位置を、LSP の位置にする
    fn pos_of(text: &str, at: usize, utf8: bool) -> Value {
        let ls = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = text[..at].matches('\n').count();
        json!({ "line": line, "character": col(&text[ls..], at - ls, utf8) })
    }

    /// hover（`fn 単語()` と説明）、definition（`fn 単語` の所。`outside` はルートの外のファイル）、
    /// references（単語の現れる所すべて）
    fn navigate(method: &str, uri: &str, text: &str, pos: &Value, utf8: bool, outside: Option<String>) -> Value {
        let at = off(text, pos, utf8);
        let Some(w) = word_at(text, at) else { return Value::Null };
        let is = |c: char| c.is_alphanumeric() || c == '_';
        let whole = |i: usize| {
            !text[..i].chars().next_back().is_some_and(is) && !text[i + w.len()..].chars().next().is_some_and(is)
        };
        let loc = |i: usize| {
            let start = pos_of(text, i, utf8);
            json!({ "uri": uri, "range": { "start": start, "end": pos_of(text, i + w.len(), utf8) } })
        };
        match method {
            "textDocument/hover" => json!({ "contents": { "kind": "markdown",
                "value": format!("```rust\nfake\n```\n\n```rust\nfn {w}()\n```\n\n---\n\n{w} の**説明**。\n\n2 段落目") } }),
            "textDocument/definition" if w == "outside" => match outside {
                Some(u) => json!([{ "targetUri": u,
                    "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                    "targetSelectionRange": { "start": { "line": 1, "character": 3 }, "end": { "line": 1, "character": 10 } } }]),
                None => Value::Null,
            },
            "textDocument/definition" => {
                let def = format!("fn {w}");
                text.match_indices(&def).next().map_or(Value::Null, |(i, _)| loc(i + 3))
            }
            // 型の定義は `struct 単語`、実装は `impl 単語` の所すべて
            "textDocument/typeDefinition" => {
                let def = format!("struct {w}");
                text.match_indices(&def).next().map_or(Value::Null, |(i, _)| loc(i + 7))
            }
            "textDocument/implementation" => {
                Value::Array(text.match_indices(&format!("impl {w}")).map(|(i, _)| loc(i + 5)).collect())
            }
            _ => Value::Array(text.match_indices(&w).map(|(i, _)| i).filter(|i| whole(*i)).map(loc).collect()),
        }
    }

    /// サーバーを動かす（`utf8` なら位置を UTF-8 で数える。`sync` は 1 なら全体、2 なら差分）
    pub fn run(r: std::io::PipeReader, mut w: std::io::PipeWriter, sh: Shared, utf8: bool, sync: u64) {
        *sh.starts.lock().unwrap() += 1;
        let mut r = BufReader::new(r);
        while let Ok(Some(m)) = read_message(&mut r) {
            let method = m["method"].as_str().unwrap_or("").to_string();
            sh.methods.lock().unwrap().push(method.clone());
            let p = &m["params"];
            let mut publish = None;
            match method.as_str() {
                "initialize" => {
                    let enc = if utf8 { "utf-8" } else { "utf-16" };
                    let mut caps = json!({ "positionEncoding": enc,
                        "textDocumentSync": { "openClose": true, "change": sync, "save": true },
                        "completionProvider": { "triggerCharacters": ["."], "resolveProvider": true },
                        "hoverProvider": true, "definitionProvider": true, "referencesProvider": true,
                        "typeDefinitionProvider": true, "implementationProvider": true, "renameProvider": true,
                        "signatureHelpProvider": { "triggerCharacters": ["(", ","] } });
                    if *sh.diag_mode.lock().unwrap() > 0 {
                        caps["diagnosticProvider"] =
                            json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
                    }
                    let _ = write_message(
                        &mut w,
                        &json!({ "jsonrpc": "2.0", "id": m["id"], "result": { "capabilities": caps } }),
                    );
                }
                "shutdown" => {
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": null }));
                }
                "exit" => return,
                "textDocument/didOpen" => {
                    let uri = p["textDocument"]["uri"].as_str().unwrap().to_string();
                    sh.docs.lock().unwrap().insert(uri.clone(), p["textDocument"]["text"].as_str().unwrap().into());
                    sh.langs.lock().unwrap().push(p["textDocument"]["languageId"].as_str().unwrap().into());
                    publish = Some((uri, p["textDocument"]["version"].clone()));
                }
                "textDocument/didChange" => {
                    let uri = p["textDocument"]["uri"].as_str().unwrap().to_string();
                    let mut docs = sh.docs.lock().unwrap();
                    let t = docs.get_mut(&uri).unwrap();
                    for c in p["contentChanges"].as_array().unwrap() {
                        let new = c["text"].as_str().unwrap();
                        match c.get("range") {
                            Some(rg) => {
                                let (s, e) = (off(t, &rg["start"], utf8), off(t, &rg["end"], utf8));
                                t.replace_range(s..e, new);
                            }
                            None => *t = new.to_string(),
                        }
                    }
                    publish = Some((uri, p["textDocument"]["version"].clone()));
                }
                "textDocument/completion" => {
                    let uri = p["textDocument"]["uri"].as_str().unwrap();
                    let text = sh.docs.lock().unwrap()[uri].clone();
                    let _ = write_message(
                        &mut w,
                        &json!({ "jsonrpc": "2.0", "id": m["id"],
                        "result": completion(&text, &p["position"], utf8) }),
                    );
                }
                "textDocument/rename" => {
                    // 単語の現れる所すべてを、新しい名前に（changes の形で）
                    let uri = p["textDocument"]["uri"].as_str().unwrap().to_string();
                    let text = sh.docs.lock().unwrap()[&uri].clone();
                    let refs = navigate("textDocument/references", &uri, &text, &p["position"], utf8, None);
                    let new = p["newName"].clone();
                    let edits: Vec<Value> = refs
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|l| json!({ "range": l["range"], "newText": new }))
                        .collect();
                    let result = json!({ "changes": { uri: edits } });
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": result }));
                }
                "textDocument/signatureHelp" => {
                    // 閉じていない `(` の前の単語の形。`,` の数がいまの引数
                    let uri = p["textDocument"]["uri"].as_str().unwrap();
                    let text = sh.docs.lock().unwrap()[uri].clone();
                    let at = off(&text, &p["position"], utf8);
                    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
                    let mut depth = 0;
                    let mut open = None;
                    for (i, c) in text[line_start..at].char_indices().rev() {
                        match c {
                            ')' => depth += 1,
                            '(' if depth == 0 => {
                                open = Some(line_start + i);
                                break;
                            }
                            '(' => depth -= 1,
                            _ => {}
                        }
                    }
                    let result = open.and_then(|o| word_at(&text, o).map(|w| (o, w))).map_or(Value::Null, |(o, w)| {
                        let n = text[o..at].matches(',').count();
                        json!({ "signatures": [{ "label": format!("fn {w}(a: i32, b: &str)"),
                            "parameters": [{ "label": "a: i32" }, { "label": "b: &str" }] }],
                            "activeSignature": 0, "activeParameter": n })
                    });
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": result }));
                }
                "textDocument/hover"
                | "textDocument/definition"
                | "textDocument/references"
                | "textDocument/typeDefinition"
                | "textDocument/implementation" => {
                    let uri = p["textDocument"]["uri"].as_str().unwrap().to_string();
                    let text = sh.docs.lock().unwrap()[&uri].clone();
                    let outside = sh.outside.lock().unwrap().clone();
                    let result = navigate(&method, &uri, &text, &p["position"], utf8, outside);
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": result }));
                }
                "textDocument/diagnostic" if *sh.cancel_pulls.lock().unwrap() > 0 => {
                    *sh.cancel_pulls.lock().unwrap() -= 1;
                    let err = json!({ "code": -32802, "message": "server cancelled the request",
                        "data": { "retriggerRequest": true } });
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "error": err }));
                }
                "textDocument/diagnostic" => {
                    let uri = p["textDocument"]["uri"].as_str().unwrap();
                    let text = sh.docs.lock().unwrap()[uri].clone();
                    let words: &[&str] = if *sh.diag_mode.lock().unwrap() == 2 { &["WARN"] } else { &["ERR", "WARN"] };
                    let result = json!({ "kind": "full", "items": diags_of(&text, utf8, words) });
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": result }));
                }
                "completionItem/resolve" => {
                    // HashMap には use を足す（rust-analyzer の自動 import と同じく、問い合わせて初めて返す）
                    let mut item = p.clone();
                    if item["label"] == "HashMap" {
                        item["additionalTextEdits"] = json!([{ "range": { "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 0 } }, "newText": "use std::collections::HashMap;\n" }]);
                    }
                    let _ = write_message(&mut w, &json!({ "jsonrpc": "2.0", "id": m["id"], "result": item }));
                }
                "textDocument/didClose" => {
                    sh.docs.lock().unwrap().remove(p["textDocument"]["uri"].as_str().unwrap());
                }
                _ => {}
            }
            let mode = *sh.diag_mode.lock().unwrap();
            if let Some((uri, version)) = publish.filter(|_| mode != 1) {
                let text = sh.docs.lock().unwrap()[&uri].clone();
                if text.contains("CRASH") {
                    return;
                }
                let d = if mode == 2 { diags_of(&text, utf8, &["ERR"]) } else { diags(&text, utf8) };
                let n = json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                    "params": { "uri": uri, "version": version, "diagnostics": d } });
                let _ = write_message(&mut w, &n);
            }
        }
    }
}

/// 偽の LSP サーバーをつなぐ（Rust のファイルに）
fn with_fake_lsp(e: &mut Editor, utf8: bool, sync: u64) -> fake_lsp::Shared {
    let sh = fake_lsp::Shared::default();
    let sh2 = sh.clone();
    e.lsp.fake = Some(Box::new(move |_cmd| {
        let (cr, cw) = std::io::pipe()?;
        let (sr, sw) = std::io::pipe()?;
        let sh = sh2.clone();
        std::thread::spawn(move || fake_lsp::run(cr, sw, sh, utf8, sync));
        Ok((Box::new(sr), Box::new(cw)))
    }));
    e.global.lsp_rust = vec!["fake-lsp".into()];
    // 補完を自動で頼むのは、止まるのを待たずに（テストを速くする）
    set(e, "completion.auto_delay_ms = 0");
    // 説明を自動で頼むのは、テストで使うときだけ（エコー領域が変わらないように）
    set(e, "hover.auto = false");
    set(e, "hover.auto_delay_ms = 0");
    sh
}

/// LSP の届いたものを受け取りながら、`cond` が成り立つまで待つ（2 秒まで）
fn lsp_wait(e: &mut Editor, mut cond: impl FnMut(&mut Editor) -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < end {
        e.lsp_tick();
        e.completion_tick(std::time::Instant::now());
        e.hover_tick(std::time::Instant::now());
        e.poll_lsp();
        if cond(e) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    false
}

fn diag_lines(e: &Editor) -> Vec<(usize, u8)> {
    let b = e.views[&1].buf;
    let buf = &e.bufs[&b].buf;
    e.diagnostics(b).iter().map(|d| (buf.line_of(d.range.start), d.severity)).collect()
}

/// 偽のサーバーのテキストが、バッファと同じになるまで待つ
fn lsp_synced(e: &mut Editor, sh: &fake_lsp::Shared) -> bool {
    lsp_wait(e, |e| sh.text().as_deref() == Some(e.cur(1).buf.text().as_str()))
}

#[test]
fn 設定の言語のサーバーは先に起動しておく() {
    let t = Tmp::new("lsp-prestart");
    std::fs::write(t.path("Cargo.toml"), "[package]\n").unwrap();
    std::fs::write(t.path("a.rs"), "fn main() {}\n").unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, true, 2);
    e.project = Some(t.0.clone());
    e.lsp_prestart();
    assert!(lsp_wait(&mut e, |_| sh.got("initialize")));
    assert_eq!(e.servers.len(), 1);
    // 1 度だけ
    e.lsp_prestart();
    assert_eq!(*sh.starts.lock().unwrap(), 1);
    // 開いたファイルは、起動しておいたサーバーにつなぐ
    open(&mut e, &t.path("a.rs"));
    assert!(lsp_wait(&mut e, |_| sh.got("textDocument/didOpen")));
    assert_eq!(*sh.starts.lock().unwrap(), 1);
    // 印が無ければ起動しない
    let u = Tmp::new("lsp-prestart-none");
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, true, 2);
    e.project = Some(u.0.clone());
    e.lsp_prestart();
    lsp_settle(&mut e);
    assert_eq!(*sh.starts.lock().unwrap(), 0);
}

#[test]
fn php_と_c_sharp_の_lsp() {
    assert_eq!(Editor::new(std::env::temp_dir()).global.lsp_php, ["intelephense", "--stdio"]);
    assert_eq!(Editor::new(std::env::temp_dir()).global.lsp_csharp, ["csharp-ls"]);
    let t = Tmp::new("lsp-php-cs");
    std::fs::write(t.path("a.php"), "<?php ERR;\n").unwrap();
    std::fs::write(t.path("b.cs"), "class A { ERR }\n").unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, false, 2);
    e.global.lsp_rust = Vec::new();
    e.global.lsp_php = vec!["fake-lsp".into()];
    e.global.lsp_csharp = vec!["fake-lsp".into()];
    e.project = Some(t.0.clone());
    open(&mut e, &t.path("a.php"));
    open(&mut e, &t.path("b.cs"));
    assert!(lsp_wait(&mut e, |_| sh.langs.lock().unwrap().len() == 2), "{:?}", sh.langs.lock().unwrap());
    // サーバーは裏で起動するので、どちらが先に初期化を終えるかは決まらない
    let mut langs = sh.langs.lock().unwrap().clone();
    langs.sort();
    assert_eq!(langs, ["csharp", "php"]);
    assert_eq!(*sh.starts.lock().unwrap(), 2, "言語ごとに 1 つ");
    assert!(lsp_wait(&mut e, |e| !diag_lines(e).is_empty()));
    assert!(mode_line(&mut e).contains("(C#)"), "{}", mode_line(&mut e));
}

#[test]
fn javascript_と_typescript_は_1_つのサーバーを共有する() {
    let t = Tmp::new("lsp-ts");
    let files = ["a.ts", "b.jsx", "c.tsx", "d.mjs"];
    for f in files {
        std::fs::write(t.path(f), "let x = ERR;\n").unwrap();
    }
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, false, 2);
    e.global.lsp_rust = Vec::new();
    e.global.lsp_typescript = vec!["fake-lsp".into()];
    e.project = Some(t.0.clone());
    for f in files {
        open(&mut e, &t.path(f));
    }
    assert!(lsp_wait(&mut e, |_| sh.langs.lock().unwrap().len() == 4), "{:?}", sh.langs.lock().unwrap());
    assert_eq!(*sh.starts.lock().unwrap(), 1, "同じルートなら 1 つのサーバー");
    assert_eq!(*sh.langs.lock().unwrap(), ["typescript", "javascriptreact", "typescriptreact", "javascript"]);
    // 診断は、どの文書にも届く
    assert!(lsp_wait(&mut e, |e| !diag_lines(e).is_empty()));
    assert!(mode_line(&mut e).contains("(JavaScript)"), "{}", mode_line(&mut e));
}

#[test]
fn 問い合わせる診断_pull_も出し_送られる診断と合わせる() {
    for mode in [1u8, 2] {
        let t = Tmp::new("lsp-pull");
        let p = t.path("a.rs");
        std::fs::write(&p, "let a = ERR;\nlet b = WARN;\n").unwrap();
        let mut e = ed("");
        let sh = with_fake_lsp(&mut e, false, 2);
        *sh.diag_mode.lock().unwrap() = mode;
        open(&mut e, &p);
        assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(0, 1), (1, 2)]), "{mode}: {:?}", diag_lines(&e));
        assert!(sh.got("textDocument/diagnostic"), "開いたら問い合わせる");
        // 編集すると、送った後に問い合わせ直す
        keys(&mut e, "M->");
        typing(&mut e, 1, "WARN ERR\n");
        assert!(
            lsp_wait(&mut e, |e| diag_lines(e) == [(0, 1), (1, 2), (2, 2), (2, 1)]),
            "{mode}: {:?}",
            diag_lines(&e)
        );
        // ERR を消すと、その診断も消える
        keys(&mut e, "M-< C-k");
        assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(1, 2), (2, 2), (2, 1)]), "{mode}: {:?}", diag_lines(&e));
    }
}

#[test]
fn 取り消された診断の問い合わせは問い合わせ直す() {
    let t = Tmp::new("lsp-pull-cancel");
    std::fs::write(t.path("a.rs"), "fn main() { ERR }\n").unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, true, 2);
    *sh.diag_mode.lock().unwrap() = 1;
    *sh.cancel_pulls.lock().unwrap() = 2;
    open(&mut e, &t.path("a.rs"));
    assert!(lsp_wait(&mut e, |e| !diag_lines(e).is_empty()), "取り消された後に問い合わせ直して、診断が出る");
    assert_eq!(*sh.cancel_pulls.lock().unwrap(), 0);
    // 取り消しが続くときは、上限で止める
    *sh.cancel_pulls.lock().unwrap() = 100;
    typing(&mut e, 1, "x");
    lsp_settle(&mut e);
    let left = *sh.cancel_pulls.lock().unwrap();
    assert!((90..=95).contains(&left), "{left}");
}

#[test]
fn lsp_を起動して差分で同期し_診断を出す() {
    let t = Tmp::new("lsp-basic");
    let p = t.path("a.rs");
    std::fs::write(&p, "fn main() {}\nlet あ = ERR;\n").unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, false, 2);
    e.resize(1, 60, 10);
    open(&mut e, &p);
    // 診断の列は、診断が届く前から出す
    assert_eq!(screen(&mut e)[0], "  fn main() {}");
    assert!(mode_line(&mut e).contains("[fake-lsp"), "{}", mode_line(&mut e));
    e.resize(1, 60, 10);
    assert!(lsp_wait(&mut e, |e| !diag_lines(e).is_empty()));
    assert_eq!(diag_lines(&e), [(1, 1)]);
    assert_eq!(&screen(&mut e)[..2], ["  fn main() {}", "E let あ = ERR;"]);
    // 範囲に下線（エラーの色）
    let (rows, _) = e.render(1).unwrap();
    let err = rows[1].iter().find(|s| s.text == "ERR").expect("ERR だけのスパン");
    assert_eq!(err.style, style::UNDERLINE_ERROR);
    assert!(mode_line(&mut e).contains("[fake-lsp E1]"), "{}", mode_line(&mut e));
    e.resize(1, 60, 10);
    // 編集を差分で送る（UTF-16 の位置。日本語の前後を変える）
    keys(&mut e, "C-n C-a");
    typing(&mut e, 1, "日本語 ");
    keys(&mut e, "C-e");
    typing(&mut e, 1, " WARN\n😀 ERR");
    keys(&mut e, "M-< C-d");
    assert!(lsp_synced(&mut e, &sh), "{:?} / {:?}", sh.text(), e.cur(1).buf.text());
    assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(1, 1), (1, 2), (2, 1)]), "{:?}", diag_lines(&e));
    // 診断の範囲は、いまのテキストの ERR の所
    let b = e.views[&1].buf;
    let text = e.cur(1).buf.text();
    let ranges: Vec<String> = e.diagnostics(b).iter().map(|d| text[d.range.clone()].to_string()).collect();
    assert_eq!(ranges, ["ERR", "WARN", "ERR"]);
    // 次 / 前の診断へ。エコー領域に出す
    keys(&mut e, "M-< M-g n");
    assert_eq!(e.point(1), text.find("ERR").unwrap());
    assert_eq!(echo(&e), "E: ERR があった（2 行目）（fake）");
    keys(&mut e, "M-g n M-g n");
    assert_eq!(e.point(1), text.rfind("ERR").unwrap());
    keys(&mut e, "M-g n");
    assert_eq!(echo(&e), "これより後に診断は無い");
    keys(&mut e, "M-g p");
    assert_eq!(e.point(1), text.find("WARN").unwrap());
    // ポイントの行に診断があれば、移っただけでもエコー領域に出す
    keys(&mut e, "M-< C-n");
    assert_eq!(echo(&e), "E: ERR があった（2 行目）（fake）");
    keys(&mut e, "C-p");
    assert_eq!(echo(&e), "");
    // 保存を知らせ、閉じたら閉じたことを知らせる
    save(&mut e);
    assert!(lsp_wait(&mut e, |_| sh.got("textDocument/didSave")));
    keys(&mut e, "C-x k RET");
    assert!(lsp_wait(&mut e, |_| sh.got("textDocument/didClose")));
}

#[test]
fn lsp_の_utf_8_と全体の同期() {
    for (utf8, sync) in [(true, 2), (true, 1), (false, 1)] {
        let t = Tmp::new(&format!("lsp-sync-{utf8}-{sync}"));
        let p = t.path("a.rs");
        std::fs::write(&p, "αβγ ERR\n").unwrap();
        let mut e = ed("");
        let sh = with_fake_lsp(&mut e, utf8, sync);
        open(&mut e, &p);
        assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(0, 1)]));
        keys(&mut e, "C-f C-f");
        typing(&mut e, 1, "日本\n");
        assert!(lsp_synced(&mut e, &sh), "{utf8} {sync}: {:?}", sh.text());
        assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(1, 1)]), "{utf8} {sync}: {:?}", diag_lines(&e));
        let b = e.views[&1].buf;
        let text = e.cur(1).buf.text();
        assert_eq!(&text[e.diagnostics(b)[0].range.clone()], "ERR");
    }
}

#[test]
fn lsp_のサーバーが止まったら知らせ_起動し直せる() {
    let t = Tmp::new("lsp-crash");
    let p = t.path("a.rs");
    std::fs::write(&p, "ERR\n").unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, true, 2);
    open(&mut e, &p);
    assert!(lsp_wait(&mut e, |e| !diag_lines(e).is_empty()));
    typing(&mut e, 1, "CRASH ");
    assert!(lsp_wait(&mut e, |e| mode_line(e).contains("[fake-lsp 止まった]")));
    assert!(diag_lines(&e).is_empty(), "止まったら診断を消す");
    e.resize(1, 100, 6);
    // 直してから起動し直す（CRASH を消す）
    keys(&mut e, "C-a M-d C-d");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "lsp-restart\n");
    assert!(echo(&e).contains("fake-lsp を起動し直した"), "{}", echo(&e));
    assert!(lsp_wait(&mut e, |e| diag_lines(e) == [(0, 1)]), "{:?}", diag_lines(&e));
    assert_eq!(*sh.starts.lock().unwrap(), 2);
}

#[test]
fn lsp_はプロジェクトの外と_見つからないコマンドには付けない() {
    let t = Tmp::new("lsp-outside");
    std::fs::create_dir_all(t.path("proj")).unwrap();
    let inside = t.path("proj").join("a.rs");
    let outside = t.path("b.rs");
    std::fs::write(&inside, "x\n").unwrap();
    std::fs::write(&outside, "x\n").unwrap();
    let mut e = ed("");
    let _sh = with_fake_lsp(&mut e, true, 2);
    e.project = Some(t.path("proj"));
    open(&mut e, &outside);
    assert!(e.cur(1).lsp.is_none());
    open(&mut e, &inside);
    assert!(e.cur(1).lsp.is_some());
    // 見つからないコマンド（偽物を外す）。*Messages* に 1 度だけ知らせる
    let mut e = ed("");
    e.lsp.enable(std::sync::Arc::new(|| {}));
    e.global.lsp_rust = vec!["syake-no-such-lsp".into()];
    open(&mut e, &outside);
    open(&mut e, &inside);
    assert!(e.cur(1).lsp.is_none());
    let b = e.buffer_by_name("*Messages*").unwrap();
    let msgs = e.bufs[&b].buf.text();
    assert_eq!(msgs.matches("syake-no-such-lsp が見つからないので、Rust の LSP は使わない").count(), 1, "{msgs}");
}

#[test]
fn プログラムを動かすプロジェクトの設定は信頼するまで使わない() {
    let t = Tmp::new("trust");
    let user = t.path("user.toml");
    std::fs::write(&user, "[filer]\nprogram = \"user-filer\"\n").unwrap();
    std::fs::create_dir_all(t.path(".syake")).unwrap();
    let proj = t.path(".syake").join("config.toml");
    let content = "[editor]\ntab_width = 3\n\n[lsp]\nrust.command = [\"proj-lsp\"]\n";
    std::fs::write(&proj, content).unwrap();
    let mut e = ed("");
    e.resize(1, 100, 10);
    e.set_config_paths(vec![user.clone(), proj.clone()]);
    // プログラムを動かさない設定は使い、動かす設定は外す。ユーザーの設定はいつも信頼する
    assert_eq!(e.global.tab_width, 3);
    assert_eq!(e.global.lsp_rust, ["rust-analyzer"]);
    assert_eq!(e.global.filer_program, "user-filer");
    assert_eq!(e.config.untrusted, [("lsp.rust.command", "config.toml:5".to_string())]);
    // 起動のときの知らせは、最初のビューに出す（ed() はビューを先に作るので、ここでは全員に出る）
    assert!(echo(&e).contains("lsp.rust.command はプログラムを動かすので、信頼するまで使わない"), "{}", echo(&e));
    let p = t.path("a.txt");
    std::fs::write(&p, "x\n").unwrap();
    open(&mut e, &p);
    assert!(mode_line(&mut e).contains("[未信頼の設定]"));
    // 内容を見せて尋ねる。n なら信頼しない
    keys(&mut e, "M-x");
    typing(&mut e, 1, "trust-project\n");
    assert_eq!(e.cur(1).name, "*trust*");
    assert!(text(&e).contains("lsp.rust.command（config.toml:5）"), "{}", text(&e));
    assert!(text(&e).contains("rust.command = [\"proj-lsp\"]"), "{}", text(&e));
    typing(&mut e, 1, "n");
    assert!(echo(&e).starts_with("信頼しなかった"), "{}", echo(&e));
    assert_eq!(e.global.lsp_rust, ["rust-analyzer"]);
    // y で信頼する
    keys(&mut e, "M-x");
    typing(&mut e, 1, "trust-project\n");
    typing(&mut e, 1, "y");
    assert!(echo(&e).contains("を信頼した"), "{}", echo(&e));
    assert_eq!(e.global.lsp_rust, ["proj-lsp"]);
    assert!(e.config.untrusted.is_empty());
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "a.txt\n");
    assert!(!mode_line(&mut e).contains("[未信頼の設定]"));
    // 内容が変われば、また信頼が要る。前に信頼した内容からの差分を見せる
    std::fs::write(&proj, content.replace("proj-lsp", "evil")).unwrap();
    e.check_config();
    assert_eq!(e.global.lsp_rust, ["rust-analyzer"]);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "trust-project\n");
    assert!(text(&e).contains("-rust.command = [\"proj-lsp\"]"), "{}", text(&e));
    assert!(text(&e).contains("+rust.command = [\"evil\"]"), "{}", text(&e));
    // 尋ねている間にファイルが変わったら、見せた内容しか信頼しない
    std::fs::write(&proj, content.replace("proj-lsp", "evil2")).unwrap();
    typing(&mut e, 1, "y");
    assert!(echo(&e).contains("まだ信頼していない"), "{}", echo(&e));
    assert_eq!(e.global.lsp_rust, ["rust-analyzer"]);
    // 信頼をやめる（いまの内容は信頼していないので、前の信頼を消す）
    keys(&mut e, "M-x");
    typing(&mut e, 1, "untrust-project\n");
    assert!(echo(&e).contains("の信頼をやめた"), "{}", echo(&e));
    // プロジェクトの filer.program も信頼が要る
    std::fs::write(&proj, "[filer]\nprogram = \"proj-filer\"\n").unwrap();
    e.check_config();
    assert_eq!(e.global.filer_program, "user-filer");
    assert_eq!(e.config.untrusted.len(), 1);
}

/// 補完の小窓を出している
fn popup_open(e: &mut Editor) -> bool {
    e.views[&1].popup.is_some()
}

/// 少しの間（200 ms）、LSP の届いたものを受け取り続ける（何も起きないことを確かめる）
fn lsp_settle(e: &mut Editor) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(200);
    while std::time::Instant::now() < end {
        e.lsp_tick();
        e.completion_tick(std::time::Instant::now());
        e.hover_tick(std::time::Instant::now());
        e.poll_lsp();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// 偽の LSP をつないだ Rust のファイルを開き、準備ができるまで待つ
fn lsp_opened(t: &Tmp, text: &str, utf8: bool) -> (Editor, fake_lsp::Shared) {
    let p = t.path("a.rs");
    std::fs::write(&p, text).unwrap();
    let mut e = ed("");
    let sh = with_fake_lsp(&mut e, utf8, 2);
    e.resize(1, 60, 12);
    open(&mut e, &p);
    assert!(lsp_wait(&mut e, |_| sh.got("textDocument/didOpen")));
    (e, sh)
}

#[test]
fn 区切りの文字の後に補完の小窓を出し_絞り込んで入れる() {
    let t = Tmp::new("capf-basic");
    let (mut e, _sh) = lsp_opened(&t, "fn main() {\n    v\n}\n", true);
    keys(&mut e, "C-n C-e");
    typing(&mut e, 1, ".");
    assert!(lsp_wait(&mut e, popup_open));
    // ポイントの下に、絞り込む文字の始まりにそろえて出す（説明と種類を右に）
    let s = screen_trim(&mut e);
    assert_eq!(s[1], "      v.");
    assert!(s[2].starts_with("  }     pop "), "{s:#?}");
    assert!(s[2].ends_with("fn(&mut self) -> Option<T>  meth"), "{s:#?}");
    assert_eq!(s[3].find("print_all"), Some(8), "{s:#?}");
    assert_eq!(s[4].find("push(…)"), Some(8), "{s:#?}");
    assert!(s[4].ends_with("fn(&mut self, T)  meth"), "{s:#?}");
    assert!(s[5].ends_with("std::collections::HashMap  st"), "{s:#?}");
    assert_eq!(s[6].find("日本語"), Some(8), "{s:#?}");
    let (rows, _) = e.render(1).unwrap();
    assert!(rows[2].iter().any(|sp| sp.style == style::POPUP_SELECTED), "最初の候補を選んでいる");
    // 打つと絞り込む（並びは sortText。無ければラベル）
    typing(&mut e, 1, "p");
    let s = screen_trim(&mut e);
    assert!(s[2].contains(" pop ") && s[4].contains(" push(…)"), "{s:#?}");
    assert!(!s[5].contains("日本語"), "{s:#?}");
    let (rows, _) = e.render(1).unwrap();
    assert!(rows[2].iter().any(|sp| sp.style == style::POPUP_SELECTED_MATCH && sp.text == "p"));
    // DEL で戻せば、また広がる
    keys(&mut e, "DEL");
    assert!(popup_open(&mut e));
    assert!(screen_trim(&mut e)[6].contains("日本語"));
    // C-n で選び、RET で入れる。ほかの所の編集（use）も当てる
    typing(&mut e, 1, "pr");
    keys(&mut e, "C-p C-n");
    keys(&mut e, "RET");
    assert!(!popup_open(&mut e));
    assert_eq!(text(&e), "use fake::print_all;\nfn main() {\n    v.print_all\n}\n");
    assert_eq!(e.point(1), text(&e).find("print_all\n").unwrap() + "print_all".len());
    // 1 つの undo で戻る
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "fn main() {\n    v.pr\n}\n");
}

#[test]
fn 補完の小窓の候補をクリックで入れる() {
    use syake_protocol::msg::{MouseKind::*, Wheel};
    let t = Tmp::new("capf-mouse");
    let (mut e, _sh) = lsp_opened(&t, "fn main() {\n    v\n}\n", true);
    e.resize(1, 60, 30);
    keys(&mut e, "C-x 2 C-x o C-n C-e");
    typing(&mut e, 1, ".");
    assert!(lsp_wait(&mut e, popup_open));
    let row = |e: &mut Editor, s: &str| screen_trim(e).iter().position(|l| l.contains(s)).unwrap() as u16;
    let at = |e: &Editor| e.views[&1].popup.as_ref().unwrap().selected();
    let y = row(&mut e, " pop ");
    press(&mut e, Wheel(Wheel::Down), 0, (10, y), "");
    assert_eq!(at(&e), 3, "ホイールで候補を送る");
    let y = row(&mut e, " print_all ");
    click(&mut e, Down, 10, y);
    assert!(!popup_open(&mut e));
    assert_eq!(text(&e), "use fake::print_all;\nfn main() {\n    v.print_all\n}\n");
    // 小窓の外のクリックは、ふつうのクリック（小窓は閉じる）
    typing(&mut e, 1, ".");
    assert!(lsp_wait(&mut e, popup_open));
    screen(&mut e);
    click(&mut e, Down, 0, 0);
    assert!(!popup_open(&mut e));
}

#[test]
fn scheme_の名前を補完する() {
    let (mut e, _t) =
        ext_ed("", ";; 2 倍にする\n(define (my-twice x) (* 2 x))\n(define-syntax my-when (syntax-rules () [(_ a) a]))");
    mx(&mut e, "steel-interaction");
    let labels = |e: &Editor| {
        e.capf_view(1, 80, 20, Default::default()).map(|v| v.rows.iter().map(|r| spans_text(r)).collect::<Vec<_>>())
    };
    // 打っている間に出る（- や ! も 1 語）
    typing(&mut e, 1, "(insert-s");
    e.completion_tick(Instant::now() + std::time::Duration::from_secs(5));
    let l = labels(&e).expect("自動で出る");
    assert!(l[0].starts_with(" insert-styled! ") && l[0].contains("syake  fn"), "{l:?}");
    keys(&mut e, "TAB");
    assert!(text_of(&e).ends_with("(insert-styled!)"), "{}", text_of(&e));
    // 自分の関数、Steel の関数、構文、式の中の変数
    let mut try_ = |s: &str, want: &str| {
        keys(&mut e, "C-x h DEL");
        typing(&mut e, 1, s);
        keys(&mut e, "C-M-i");
        let l = labels(&e).unwrap_or_else(|| vec![text_of(&e)]);
        assert!(l[0].contains(want), "{s}: {l:?}");
    };
    try_("(my-tw", "(my-twice");
    try_("(string-app", "(string-append");
    try_("(my-wh", "(my-when");
    try_("(syntax-ru", "(syntax-rules");
    try_("(let ([counter-a 1]) (+ counter-", "(+ counter-a");
    try_("(define (hidden-one a) a)\n(hidden-", "\n(hidden-one");
    // 同じ名前が、いちばん上
    try_("(map", " map func lst . lsts");
    // 文字列、コメント、定義する名前の所では、自動では出さない
    for s in ["\"insert-s", ";; insert-s", "(define insert-s", "(define (insert-s"] {
        keys(&mut e, "C-g C-x h DEL");
        typing(&mut e, 1, s);
        e.completion_tick(Instant::now() + std::time::Duration::from_secs(5));
        assert_eq!(labels(&e), None, "{s}");
    }
}

#[test]
fn scheme_の関数の説明を出す() {
    let (mut e, _t) = ext_ed("", ";; 2 倍にする\n(define (my-twice x) (* 2 x))");
    mx(&mut e, "steel-interaction");
    let mut help = |s: &str| {
        keys(&mut e, "C-g C-x h DEL");
        typing(&mut e, 1, s);
        keys(&mut e, "C-g C-h .");
        let v = e.hover_view(1, 80, 20, Default::default());
        v.map(|v| v.rows.iter().map(|r| spans_text(r).trim().to_string()).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default()
    };
    assert_eq!(help("(insert!"), "(insert! 文字列)\n\nポイントに入れます。ポイントは、入れた文字の後ろへ動きます。");
    assert!(help("(insert! \"abc").starts_with("(insert! 文字列)"), "文字列の中では、呼んでいる関数");
    assert_eq!(help("(my-twice 1"), "(my-twice x)\n\n2 倍にする");
    assert!(help("(map").starts_with("(map func lst . lsts)\n\nApplies"), "{}", help("(map"));
    assert_eq!(help("(caddar"), "(caddar _)");
    assert_eq!(help(";; 上の説明\n(define (own-one a [b 1]) a)\n(own-one"), "(own-one a [b 1])\n\n上の説明");
    assert_eq!(help("xyzzy"), "");
    // 止まったら、形をエコー領域に
    keys(&mut e, "C-x h DEL");
    typing(&mut e, 1, "(insert! x ");
    e.hover_tick(Instant::now() + std::time::Duration::from_secs(5));
    assert_eq!(echo(&e), "(insert! 文字列)");
    // C-h f（評価したばかりの関数も）
    eval(&mut e, "(define (brand-new p q) p)");
    keys(&mut e, "C-h f");
    assert!(e.views[&1].mini.is_some());
    typing(&mut e, 1, "brand-new");
    keys(&mut e, "RET");
    assert_eq!(text_of(&e), "brand-new\n\n(brand-new _ _)\n");
    assert_eq!(eval(&mut e, "(function-documentation \"no-such\")"), "#false");
}

#[test]
fn 補完の候補をすべてのカーソルに入れる() {
    let t = Tmp::new("capf-cursors");
    let (mut e, _sh) = lsp_opened(&t, "v\nv\nw\n", true);
    e.ext_start_now(vec![]);
    keys(&mut e, "M-< C-SPC C-n C-n C-e C-x m l");
    assert_eq!(e.cursor_count(1), 3);
    typing(&mut e, 1, ".p");
    lsp_settle(&mut e);
    assert!(!popup_open(&mut e), "自動では出さない");
    keys(&mut e, "C-M-i");
    assert!(lsp_wait(&mut e, popup_open));
    typing(&mut e, 1, "r");
    assert!(popup_open(&mut e), "打てば絞り込む");
    keys(&mut e, "RET");
    let want = "use fake::print_all;\nv.print_all\nv.print_all\nw.print_all\n";
    assert_eq!(text(&e), want);
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), want.replace("all\n", "all!\n"), "カーソルは、入れた文字の後ろ");
    keys(&mut e, "C-/ C-/");
    assert_eq!(text(&e), "v.pr\nv.pr\nw.pr\n");
    typing(&mut e, 1, "?");
    assert_eq!(text(&e), "v.pr?\nv.pr?\nw.pr?\n");
}

#[test]
fn スニペットの欄を_tab_で順に移る() {
    let t = Tmp::new("capf-snippet");
    let (mut e, _sh) = lsp_opened(&t, "x\n", true);
    keys(&mut e, "C-e");
    typing(&mut e, 1, ".pu");
    assert!(lsp_wait(&mut e, popup_open));
    keys(&mut e, "TAB");
    assert_eq!(text(&e), "x.push(value)\n");
    // 欄の既定の文字を選んでいる（色を付ける）。打つと置き換える
    assert_eq!(e.point(1), 7);
    let (rows, _) = e.render(1).unwrap();
    assert!(rows[0].iter().any(|sp| sp.style == style::SNIPPET_FIELD && sp.text == "value"));
    typing(&mut e, 1, "42");
    assert_eq!(text(&e), "x.push(42)\n");
    // 最後の欄から TAB で $0 へ移って終わる。その後の TAB はタブを入れる
    keys(&mut e, "TAB");
    assert_eq!(e.point(1), 10);
    assert!(e.views[&1].snippet.is_none());
    // C-d で既定の文字を消す。ポイントがスニペットの外へ出たら終わる
    keys(&mut e, "C-e RET");
    typing(&mut e, 1, "y.pu");
    assert!(lsp_wait(&mut e, popup_open));
    keys(&mut e, "TAB C-d");
    assert_eq!(text(&e), "x.push(42)\ny.push()\n");
    assert!(e.views[&1].snippet.is_some());
    keys(&mut e, "C-a");
    assert!(e.views[&1].snippet.is_none());
}

#[test]
fn キーで補完を出し_候補が_1_つならそのまま入れる() {
    let t = Tmp::new("capf-manual");
    // UTF-16 の位置で、日本語の後ろ
    let (mut e, sh) = lsp_opened(&t, "αβ 日\n", false);
    set(&mut e, "completion.auto = false");
    keys(&mut e, "C-e");
    typing(&mut e, 1, "本");
    lsp_settle(&mut e);
    assert!(!popup_open(&mut e), "自動で出さない");
    keys(&mut e, "M-TAB");
    assert!(lsp_wait(&mut e, |e| text(e) == "αβ 日本語\n"), "{}", text(&e));
    assert!(lsp_synced(&mut e, &sh));
    // 候補が無ければ知らせる
    keys(&mut e, "C-e");
    typing(&mut e, 1, " zz");
    keys(&mut e, "C-M-i");
    assert!(lsp_wait(&mut e, |e| echo(e) == "補完の候補が無い"), "{}", echo(&e));
    // LSP の無いバッファ
    let mut e2 = ed("x");
    keys(&mut e2, "M-TAB");
    assert!(echo(&e2).contains("補完を使えない"), "{}", echo(&e2));
}

#[test]
fn 単語を打って止まると小窓を出し_ほかのコマンドで閉じる() {
    let t = Tmp::new("capf-auto");
    let (mut e, sh) = lsp_opened(&t, "\n\n\n\n\n\n\n\n\n", true);
    // 1 文字では頼まない
    typing(&mut e, 1, "p");
    lsp_settle(&mut e);
    assert!(!sh.got("textDocument/completion"));
    typing(&mut e, 1, "u");
    assert!(lsp_wait(&mut e, popup_open));
    keys(&mut e, "C-g");
    assert!(!popup_open(&mut e));
    assert_eq!(text(&e), "pu\n\n\n\n\n\n\n\n\n", "C-g は小窓を閉じるだけ");
    // クライアントが優先の経路で送る C-g も、小窓を閉じるだけ
    typing(&mut e, 1, "s");
    assert!(lsp_wait(&mut e, popup_open));
    e.keyboard_quit(1);
    assert!(!popup_open(&mut e));
    assert_eq!(echo(&e), "Quit（補完）");
    keys(&mut e, "DEL");
    typing(&mut e, 1, "s");
    assert!(lsp_wait(&mut e, popup_open));
    keys(&mut e, "C-b");
    assert!(!popup_open(&mut e));
    // 画面の下の方では、ポイントの上に出す
    keys(&mut e, "M->");
    typing(&mut e, 1, "pu");
    assert!(lsp_wait(&mut e, popup_open));
    let s = screen_trim(&mut e);
    let at = s.iter().position(|l| l == "  pu").unwrap();
    assert!(s[at - 1].starts_with("   push(…)"), "{s:#?}");
    // 文字を打ち続けて候補が無くなったら閉じる
    typing(&mut e, 1, "q");
    assert!(!popup_open(&mut e));
    // 自動をやめる
    set(&mut e, "completion.auto = false");
    keys(&mut e, "RET");
    typing(&mut e, 1, "pu");
    lsp_settle(&mut e);
    assert!(!popup_open(&mut e));
}

#[test]
fn 入れた候補のほかの所の編集を問い合わせて当てる() {
    let t = Tmp::new("capf-resolve");
    let (mut e, sh) = lsp_opened(&t, "fn main() {\n    \n}\n", true);
    keys(&mut e, "C-n C-e");
    typing(&mut e, 1, "Ha");
    assert!(lsp_wait(&mut e, popup_open));
    keys(&mut e, "RET");
    assert_eq!(text(&e), "fn main() {\n    HashMap\n}\n");
    // 問い合わせの返事が届いたら、use を足す（ポイントは入れた候補の後ろのまま）
    assert!(lsp_wait(&mut e, |e| text(e).starts_with("use std::collections::HashMap;\n")), "{}", text(&e));
    assert_eq!(text(&e), "use std::collections::HashMap;\nfn main() {\n    HashMap\n}\n");
    assert_eq!(e.point(1), text(&e).find("HashMap\n}").unwrap() + "HashMap".len());
    assert!(sh.got("completionItem/resolve"));
    assert!(lsp_synced(&mut e, &sh));
}

const NAV: &str = "fn main() {\n    helper(1);\n    helper(2);\n}\n\nfn helper(x: i32) {}\n";

#[test]
fn 定義へ移り_戻る() {
    let t = Tmp::new("xref-def");
    let (mut e, _sh) = lsp_opened(&t, NAV, true);
    keys(&mut e, "C-n C-a M-f M-b");
    let from = e.point(1);
    keys(&mut e, "M-.");
    let def = NAV.find("fn helper").unwrap() + 3;
    assert!(lsp_wait(&mut e, |e| e.point(1) == def), "{}", e.point(1));
    keys(&mut e, "M-,");
    assert_eq!(e.point(1), from);
    keys(&mut e, "M-,");
    assert_eq!(echo(&e), "戻る場所が無い");
    // 定義が無い（main の中の数字）
    keys(&mut e, "C-f C-f C-f C-f C-f C-f C-f");
    keys(&mut e, "M-.");
    assert!(lsp_wait(&mut e, |e| echo(e) == "定義が見つからない"), "{}", echo(&e));
    // LSP の無いバッファ
    let mut e2 = ed("x");
    keys(&mut e2, "M-.");
    assert!(echo(&e2).contains("LSP を使っていない"), "{}", echo(&e2));
}

#[test]
fn 参照をミニバッファで選び_下見して移る() {
    let t = Tmp::new("xref-refs");
    let (mut e, _sh) = lsp_opened(&t, NAV, true);
    e.resize(1, 80, 20);
    keys(&mut e, "M->");
    keys(&mut e, "C-p C-a M-f M-f");
    let from = e.point(1);
    keys(&mut e, "M-?");
    assert!(lsp_wait(&mut e, |e| e.views[&1].mini.is_some()));
    let s = screen_trim(&mut e);
    let at = s.iter().position(|l| l.contains("参照（3 件）")).expect("プロンプト");
    assert_eq!(&s[at + 1..at + 4], ["a.rs:2:5: helper(1);", "a.rs:3:5: helper(2);", "a.rs:6:4: fn helper(x: i32) {}"]);
    // 選んでいる場所を本文に見せる
    assert_eq!(e.point(1), NAV.find("helper(1)").unwrap());
    keys(&mut e, "C-n");
    assert_eq!(e.point(1), NAV.find("helper(2)").unwrap());
    // C-g で元に戻る
    keys(&mut e, "C-g");
    assert_eq!(e.point(1), from);
    // 絞り込んで RET で移り、M-, で戻る
    keys(&mut e, "M-?");
    assert!(lsp_wait(&mut e, |e| e.views[&1].mini.is_some()));
    typing(&mut e, 1, "(2)\n");
    assert!(e.views[&1].mini.is_none());
    assert_eq!(e.point(1), NAV.find("helper(2)").unwrap());
    keys(&mut e, "M-,");
    assert_eq!(e.point(1), from);
}

#[test]
fn 型の定義と実装へ移る() {
    let t = Tmp::new("xref-type");
    let src = "struct Foo;\nimpl Foo {}\nimpl Foo {}\nfn main() { let x: Foo; }\n";
    let (mut e, _sh) = lsp_opened(&t, src, true);
    e.set_point(1, src.find(": Foo").unwrap() + 3);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "lsp-find-type-definition\n");
    assert!(lsp_wait(&mut e, |e| e.point(1) == 7), "{}", e.point(1));
    keys(&mut e, "M-,");
    // 実装は 2 つあるので選ぶ
    keys(&mut e, "M-x");
    typing(&mut e, 1, "lsp-find-implementation\n");
    assert!(lsp_wait(&mut e, |e| e.views[&1].mini.is_some()));
    assert!(echo_line(&mut e).contains("実装（2 件）"), "{}", echo_line(&mut e));
    keys(&mut e, "C-n RET");
    assert_eq!(e.point(1), src.find("impl Foo {}\nfn").unwrap() + 5);
}

#[test]
fn 参照を_xref_バッファに出し_n_と_p_で見て_ret_で移る() {
    let t = Tmp::new("xref-buffer");
    let (mut e, _sh) = lsp_opened(&t, NAV, true);
    e.resize(1, 80, 20);
    keys(&mut e, "C-n C-a M-f M-b");
    keys(&mut e, "C-u M-?");
    assert!(lsp_wait(&mut e, |e| e.cur(1).name == "*xref*"), "{}", e.cur(1).name);
    assert_eq!(text(&e), "参照（3 件）\na.rs\n  2:5: helper(1);\n  3:5: helper(2);\n  6:4: fn helper(x: i32) {}\n");
    assert_eq!(lc(&e), (2, 0), "最初の項目の行");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 2, "ほかのウィンドウに出す");
    // n で次の項目へ移り、ほかのウィンドウに見せる（選ぶのは一覧のまま）
    keys(&mut e, "n");
    assert_eq!(lc(&e), (3, 0));
    let other = e.views[&1].wins.others.values().next().unwrap();
    assert_eq!(e.bufs[&other.buf_id()].name, "a.rs");
    // RET で移る（ほかのウィンドウを選ぶ）
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "a.rs");
    assert_eq!(e.point(1), NAV.find("helper(2)").unwrap());
    // ミニバッファで選んでいる途中の C-c C-o でも出す
    keys(&mut e, "C-x 1 M-?");
    assert!(lsp_wait(&mut e, |e| e.views[&1].mini.is_some()));
    keys(&mut e, "C-c C-o");
    assert!(e.views[&1].mini.is_none());
    assert_eq!(e.cur(1).name, "*xref*");
    // g は作り直せない、q で閉じる
    keys(&mut e, "g");
    assert!(echo(&e).contains("作り直せない"), "{}", echo(&e));
    keys(&mut e, "q");
    assert_ne!(e.cur(1).name, "*xref*");
}

#[test]
fn 診断の一覧を出し_g_で作り直す() {
    let t = Tmp::new("diag-list");
    let (mut e, _sh) = lsp_opened(&t, "fn main() {\n    ERR;\n    WARN;\n}\n", true);
    e.resize(1, 80, 20);
    assert!(lsp_wait(&mut e, |e| diag_lines(e).len() == 2));
    keys(&mut e, "M-x");
    typing(&mut e, 1, "flymake-show-buffer-diagnostics\n");
    assert_eq!(e.cur(1).name, "*Flymake diagnostics for `a.rs`*");
    let t1 = text(&e);
    assert_eq!(
        t1,
        "a.rs の診断（2 件）\na.rs\n  2:5: E ERR があった（2 行目）（fake）\n  3:5: W WARN があった（3 行目）（fake）\n"
    );
    // 診断が変わったら g で作り直す
    keys(&mut e, "C-x o M-< C-n C-e");
    typing(&mut e, 1, " ERR;");
    assert!(lsp_wait(&mut e, |e| diag_lines(e).len() == 3));
    keys(&mut e, "C-x o g");
    assert!(text(&e).starts_with("a.rs の診断（3 件）"), "{}", text(&e));
    // RET で移る
    keys(&mut e, "M-< n RET");
    assert_eq!(e.cur(1).name, "a.rs");
    assert_eq!(lc(&e), (1, 4));
    // プロジェクトの診断
    keys(&mut e, "M-x");
    typing(&mut e, 1, "flymake-show-project-diagnostics\n");
    assert!(text(&e).starts_with("プロジェクトの診断（3 件）"), "{}", text(&e));
    // q で、一覧のために分けたウィンドウを消す（emacs の quit-restore）
    keys(&mut e, "q");
    assert!(e.views[&1].wins.others.is_empty());
    assert_eq!(e.cur(1).name, "a.rs");
    // もとから分けてあったウィンドウに出したときは、消さずに前のバッファに戻す
    keys(&mut e, "C-x 2 M-x");
    typing(&mut e, 1, "flymake-show-buffer-diagnostics\n");
    keys(&mut e, "q");
    assert_eq!(e.views[&1].wins.others.len(), 1);
    assert_eq!(e.cur(1).name, "a.rs");
}

#[test]
fn 名前を変える() {
    let t = Tmp::new("rename");
    let (mut e, sh) = lsp_opened(&t, NAV, true);
    keys(&mut e, "C-n C-a M-f M-b M-x");
    typing(&mut e, 1, "lsp-rename\n");
    assert!(echo_line(&mut e).contains("helper の新しい名前: helper"), "{}", echo_line(&mut e));
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, "assist\n");
    assert!(lsp_wait(&mut e, |e| text(e).contains("assist(1)")), "{}", text(&e));
    assert_eq!(text(&e), NAV.replace("helper", "assist"));
    assert!(echo(&e).contains("helper を assist に変えた（1 ファイル、3 か所。保存していない）"), "{}", echo(&e));
    assert!(e.cur(1).buf.is_modified());
    assert!(lsp_synced(&mut e, &sh));
    keys(&mut e, "C-/");
    assert_eq!(text(&e), NAV, "1 回の undo で戻る");
    // 同じ名前なら頼まない
    keys(&mut e, "M-x");
    typing(&mut e, 1, "lsp-rename\n\n");
    assert_eq!(echo(&e), "名前を変えなかった");
}

#[test]
fn 引数のヒントを出し_引数の位置を追う() {
    let t = Tmp::new("signature");
    let (mut e, sh) = lsp_opened(&t, "fn main() {\n    \n}\n", true);
    e.resize(1, 60, 12);
    keys(&mut e, "C-n C-e");
    typing(&mut e, 1, "helper(");
    assert!(lsp_wait(&mut e, |e| e.views[&1].sig.is_some()));
    assert_eq!(echo_line(&mut e).trim_end(), "fn helper(a: i32, b: &str)");
    let (rows, _) = e.render(1).unwrap();
    let echo_row = &rows[rows.len() - 1];
    assert!(echo_row.iter().any(|s| s.text == "a: i32" && s.style == style::CAND_MATCH), "{echo_row:?}");
    // , を打つと次の引数
    typing(&mut e, 1, "1, ");
    assert!(lsp_wait(&mut e, |e| {
        let (rows, _) = e.render(1).unwrap();
        rows[rows.len() - 1].iter().any(|s| s.text == "b: &str" && s.style == style::CAND_MATCH)
    }));
    // 括弧を閉じて外に出たら消える
    typing(&mut e, 1, "x)");
    keys(&mut e, "C-e");
    assert!(lsp_wait(&mut e, |e| e.views[&1].sig.is_none() && e.views[&1].sig_req.is_none()));
    assert!(lsp_synced(&mut e, &sh));
    // C-g でも消える
    typing(&mut e, 1, ";\nhelper(");
    assert!(lsp_wait(&mut e, |e| e.views[&1].sig.is_some()));
    keys(&mut e, "C-g");
    assert!(e.views[&1].sig.is_none());
    // 設定で切れる
    set(&mut e, "signature.auto = false");
    typing(&mut e, 1, "1,");
    lsp_settle(&mut e);
    assert!(e.views[&1].sig.is_none());
    keys(&mut e, "M-x");
    typing(&mut e, 1, "lsp-signature-activate\n");
    assert!(lsp_wait(&mut e, |e| e.views[&1].sig.is_some()));
}

#[test]
fn ルートの外の定義は読み取り専用で開き_元のサーバーにつなぐ() {
    let t = Tmp::new("xref-outside");
    let lib = Tmp::new("xref-outside-lib");
    let lib_path = lib.path("lib.rs");
    std::fs::write(&lib_path, "// ライブラリ\nfn outside() {}\n").unwrap();
    let (mut e, sh) = lsp_opened(&t, "fn main() { outside(); }\n", true);
    *sh.outside.lock().unwrap() = Some(crate::lsp::path_to_uri(&lib_path));
    e.set_point(1, "fn main() { out".len());
    keys(&mut e, "M-.");
    assert!(lsp_wait(&mut e, |e| e.cur(1).name == "lib.rs"));
    assert_eq!(e.point(1), "// ライブラリ\nfn ".len());
    assert!(e.cur(1).read_only);
    let key = e.cur(1).lsp.as_ref().map(|d| d.key.clone()).expect("つないだ");
    assert_eq!(key.root, t.path(""), "飛んできた元のサーバー");
    assert_eq!(e.servers.len(), 1);
    keys(&mut e, "M-,");
    assert_eq!(e.cur(1).name, "a.rs");
}

#[test]
fn 説明を自動でエコー領域に出し_キーで小窓に出す() {
    let t = Tmp::new("hover");
    let (mut e, _sh) = lsp_opened(&t, NAV, true);
    set(&mut e, "hover.auto = true");
    e.resize(1, 60, 20);
    // 記号の上で止まると、関数の形をエコー領域に出す
    keys(&mut e, "C-n C-a M-f");
    assert!(lsp_wait(&mut e, |e| echo(e) == "fn helper()"), "{}", echo(&e));
    // 記号の外では頼まない
    keys(&mut e, "C-a");
    lsp_settle(&mut e);
    assert_eq!(echo(&e), "");
    // C-h . で全文を小窓に出し、次のコマンドで閉じる
    keys(&mut e, "M-f C-h .");
    assert!(lsp_wait(&mut e, |e| e.views[&1].hover_popup.is_some()));
    let s = screen_trim(&mut e);
    let at = s.iter().position(|l| l.contains("helper(1);")).unwrap();
    // 小窓はポイントの桁から（左の 1 桁は空ける）
    assert_eq!(s[at + 1], "      helpe fake", "{s:#?}");
    assert!(s[at + 3].ends_with(" fn helper()"), "{s:#?}");
    assert!(s[at + 4].ends_with("helper ---------------"), "{s:#?}");
    assert!(s.iter().any(|l| l.ends_with("helper の説明。")), "{s:#?}");
    // もう一度 C-h . で *lsp-help* に全文
    keys(&mut e, "C-h .");
    assert_eq!(e.cur(1).name, "*lsp-help*");
    assert_eq!(text(&e), "fake\n\nfn helper()\n----\nhelper の説明。\n\n2 段落目\n");
    keys(&mut e, "C-x b RET");
    keys(&mut e, "C-h .");
    assert!(lsp_wait(&mut e, |e| e.views[&1].hover_popup.is_some()));
    keys(&mut e, "C-f");
    assert!(e.views[&1].hover_popup.is_none());
    // C-g は閉じるだけ
    keys(&mut e, "C-h .");
    assert!(lsp_wait(&mut e, |e| e.views[&1].hover_popup.is_some()));
    e.keyboard_quit(1);
    assert!(e.views[&1].hover_popup.is_none());
}

// ---------------------------------------------------------------------------
// comint（M-x shell）
// ---------------------------------------------------------------------------

/// OSC 133 の印を付けたプロンプト
const PROMPT: &str = "\x1b]133;A\x07$ \x1b]133;B\x07";

/// PTY を使わないシェルの *shell*（端末は 30 桁 × 6 行）
fn comint_ed() -> (Editor, u32) {
    let mut e = ed("");
    e.resize(1, 40, 10);
    let b = e.comint_test_open(1, crate::comint::Session::detached(30, 6));
    (e, b)
}

/// シェルの出力のつもりで渡し、バッファに写す
fn comint_feed(e: &mut Editor, b: u32, s: &str) {
    e.comint_session(b).unwrap().feed(s.as_bytes());
    e.poll_comint();
}

/// シェルに送ったもの（送った分は消す）
fn comint_sent(e: &Editor, b: u32) -> String {
    let s = e.comint_session(b).unwrap();
    String::from_utf8(std::mem::take(&mut s.info.lock().unwrap().sent)).unwrap()
}

#[test]
fn comint_で入力を送り_出力を写す() {
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, PROMPT);
    assert_eq!(text(&e), "$ ");
    assert_eq!(e.point(1), 2);
    assert!(screen(&mut e).iter().any(|l| l.contains("*shell*") && l.contains("(Shell:run)")));
    typing(&mut e, 1, "echo hi");
    keys(&mut e, "RET");
    assert_eq!(comint_sent(&e, b), "echo hi\r");
    assert_eq!(text(&e), "$ echo hi", "エコーが届くまでは、送った入力をそのまま見せる");
    comint_feed(&mut e, b, &format!("echo hi\r\n\x1b]133;C\x07hi\r\n\x1b]133;D;0\x07{PROMPT}"));
    assert_eq!(text(&e), "$ echo hi\nhi\n$ ");
    assert_eq!(e.point(1), text(&e).len(), "ポイントは出力の後ろへ動く");
    // 入力の途中で出力が届いても、入力は残る
    typing(&mut e, 1, "pw");
    comint_feed(&mut e, b, "bg\r\n");
    assert_eq!(text(&e), "$ echo hi\nhi\n$ bg\npw");
    assert_eq!(e.point(1), text(&e).len());
    keys(&mut e, "C-c C-u");
    assert_eq!(text(&e), "$ echo hi\nhi\n$ bg\n");
    // 履歴
    keys(&mut e, "M-p");
    assert!(text(&e).ends_with("bg\necho hi"));
    keys(&mut e, "M-p");
    assert_eq!(echo(&e), "履歴の始まり");
    keys(&mut e, "M-n");
    assert!(text(&e).ends_with("bg\n"), "履歴の後ろは空の入力");
    // 制御文字: C-c C-c、入力が空なら C-d は EOF
    keys(&mut e, "C-c C-c C-d");
    assert_eq!(comint_sent(&e, b), "\x03\x04");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-b C-d");
    assert!(comint_sent(&e, b).is_empty(), "入力があれば C-d は文字を消す");
    assert!(text(&e).ends_with("bg\n"));
}

#[test]
fn comint_の_c_a_と_前の行での_ret() {
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, &format!("{PROMPT}ls\r\n\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07{PROMPT}"));
    assert_eq!(text(&e), "$ ls\na b\n$ ");
    typing(&mut e, 1, "abc");
    keys(&mut e, "C-a");
    assert_eq!(e.point(1), "$ ls\na b\n$ ".len(), "プロンプトの後ろ");
    keys(&mut e, "C-a");
    assert_eq!(e.point(1), "$ ls\na b\n".len(), "そこにいれば行の先頭");
    keys(&mut e, "C-c C-p");
    assert_eq!(e.point(1), 2, "前のプロンプトの後ろ");
    keys(&mut e, "C-c C-n");
    assert_eq!(e.point(1), "$ ls\na b\n$ ".len());
    // 前の行で RET: その行の入力（プロンプトを除く）を末尾に写して送る
    keys(&mut e, "M-< C-e RET");
    assert_eq!(comint_sent(&e, b), "ls\r");
    assert_eq!(text(&e), "$ ls\na b\n$ ls");
    comint_feed(&mut e, b, &format!("ls\r\n\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07{PROMPT}"));
    assert_eq!(text(&e), "$ ls\na b\n$ ls\na b\n$ ");
    keys(&mut e, "M-p");
    assert!(text(&e).ends_with("\n$ ls"), "送り直したものも履歴に入る");
    keys(&mut e, "M-p");
    assert_eq!(echo(&e), "履歴の始まり", "同じものは続けて入れない");
}

#[test]
fn comint_は画面から押し出された行を失わない() {
    let (mut e, b) = comint_ed();
    // 写す前に libghostty-vt のスクロールバック（約 600 行）を超えても、行は失わない
    let mut out = String::new();
    for i in 1..=3000 {
        out.push_str(&format!("line {i}\r\n"));
    }
    e.comint_session(b).unwrap().feed(out.as_bytes());
    comint_feed(&mut e, b, PROMPT);
    let t = text(&e);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines.len(), 3001);
    assert_eq!((lines[0], lines[2999], lines[3000]), ("line 1", "line 3000", "$ "));
    // 端末の幅（30 桁）を超える行は、つないで 1 行にする（画面から押し出されて確定したものも）
    let long = "0123456789".repeat(10);
    comint_feed(&mut e, b, &format!("{long}\r\n{}", "x\r\n".repeat(10)));
    assert!(text(&e).contains(&format!("\n$ {long}\nx\n")), "{}", text(&e));
}

#[test]
fn comint_のシェルが終わる_osc7_のディレクトリ_大きさ() {
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, &format!("\x1b]7;file://host/tmp/a%20b\x07{PROMPT}"));
    assert_eq!(e.default_directory(1), PathBuf::from("/tmp/a b"), "C-x C-f などは、シェルのディレクトリから");
    // ウィンドウの大きさに合わせる（幅は 1 桁減らす）
    e.resize(1, 60, 12);
    e.comint_tick();
    let (cols, _) = e.comint_session(b).unwrap().size();
    assert_eq!(cols, 59);
    // 終わったら、そう書く
    e.comint_session(b).unwrap().info.lock().unwrap().exited =
        Some(syake_pty::ExitStatus { code: Some(3), closed_by_us: false });
    e.poll_comint();
    assert_eq!(text(&e), "$ \nプロセス test は終了した（終了コード 3）\n");
    assert!(screen(&mut e).iter().any(|l| l.contains("(Shell:exit 3)")));
    keys(&mut e, "RET");
    assert!(echo(&e).contains("シェルは動いていない"), "{}", echo(&e));
}

#[test]
fn comint_は出力の色を写す() {
    use syake_protocol::msg::{Attr, Rgb};
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, &format!("\x1b[31mred\x1b[0m plain \x1b[1;32m緑\x1b[0m\r\n{PROMPT}"));
    assert_eq!(text(&e), "red plain 緑\n$ ");
    let red = Attr { fg: Some(Rgb::Index(1)), bg: None, flags: 0 };
    let green = Attr { fg: Some(Rgb::Index(2)), bg: None, flags: syake_protocol::msg::attr::BOLD };
    assert_eq!(e.comint_colors(b, 0..100), vec![(0..3, red), (10..13, green)]);
    // 描くときは Span の attr で色を付ける
    let (rows, _) = e.render(1).unwrap();
    let red_span = rows.iter().flatten().find(|s| s.text == "red").expect("red の Span");
    assert_eq!(red_span.attr, Some(red));
    // 画面から押し出されて確定した行の色も残る（Anchor で持つ）
    comint_feed(&mut e, b, &"x\r\n".repeat(10));
    let c = e.comint_colors(b, 0..100);
    assert!(c.contains(&(0..3, red)) && c.contains(&(10..13, green)), "{c:?}");
}

#[test]
fn comint_はシェル統合が無ければプロンプトの形で区切る() {
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, "banner\r\nC:\\work> ");
    typing(&mut e, 1, "dir");
    keys(&mut e, "C-a");
    assert_eq!(e.point(1), "banner\nC:\\work> ".len(), "プロンプトの形の後ろ");
    keys(&mut e, "C-e RET");
    comint_feed(&mut e, b, "dir\r\nfile.txt\r\nC:\\work> ");
    assert_eq!(text(&e), "banner\nC:\\work> dir\nfile.txt\nC:\\work> ");
    keys(&mut e, "C-c C-p");
    assert_eq!(e.point(1), "banner\nC:\\work> ".len(), "前のプロンプトへ");
    keys(&mut e, "C-c C-o");
    assert_eq!(text(&e), "banner\nC:\\work> dir\n*** 出力を消した ***\nC:\\work> ");
}

#[test]
fn comint_の出力を消す_見せる_すべて消す() {
    // 2 行のプロンプト（starship など。最初の行も OSC 133 のプロンプト）
    const P2: &str = "\x1b]133;A\x07~/w\r\n$ \x1b]133;B\x07";
    let (mut e, b) = comint_ed();
    comint_feed(&mut e, b, &format!("{P2}ls\r\n\x1b]133;C\x07a\r\nb\r\n\x1b]133;D;0\x07{P2}"));
    assert_eq!(text(&e), "~/w\n$ ls\na\nb\n~/w\n$ ");
    typing(&mut e, 1, "pwd");
    keys(&mut e, "C-c C-r");
    assert_eq!(e.point(1), "~/w\n$ ls\n".len(), "出力の始まりへ");
    keys(&mut e, "C-u C-c C-o");
    assert_eq!(text(&e), "~/w\n$ ls\n*** 出力を消した ***\n~/w\n$ pwd", "2 行のプロンプトの最初の行は残す");
    assert_eq!(e.kill_ring[0], "a\nb\n", "C-u なら kill ring に");
    // 消した後も、出力は写り続ける
    keys(&mut e, "RET");
    comint_feed(&mut e, b, &format!("pwd\r\n\x1b]133;C\x07/w\r\n\x1b]133;D;0\x07{P2}"));
    assert_eq!(text(&e), "~/w\n$ ls\n*** 出力を消した ***\n~/w\n$ pwd\n/w\n~/w\n$ ");
    // 出力の無いコマンドの後では、消すものが無い
    keys(&mut e, "RET");
    comint_feed(&mut e, b, &format!("\r\n\x1b]133;D;0\x07{P2}"));
    keys(&mut e, "C-c C-o");
    assert_eq!(echo(&e), "消す出力が無い");
    keys(&mut e, "C-c M-o");
    assert_eq!(text(&e), "~/w\n$ ");
    typing(&mut e, 1, "x");
    assert_eq!(text(&e), "~/w\n$ x", "入力はそのまま打てる");
}

#[test]
fn comint_の入力の履歴をファイルに残し_m_r_で選ぶ() {
    let t = Tmp::new("comint-hist");
    std::fs::write(t.path("test"), "old 1\nold\\n2\nold 3\n").unwrap();
    let mut e = ed("");
    e.resize(1, 40, 10);
    e.comint_history_dir = Some(t.0.clone());
    e.global.shell_history_size = 2;
    let b = e.comint_test_open(1, crate::comint::Session::detached(30, 6));
    assert_eq!(std::fs::read_to_string(t.path("test")).unwrap(), "old\\n2\nold 3\n", "多すぎれば古いものを捨てる");
    comint_feed(&mut e, b, PROMPT);
    keys(&mut e, "M-p");
    assert_eq!(text(&e), "$ old 3");
    keys(&mut e, "M-p");
    assert_eq!(text(&e), "$ old\n2", "改行を含む入力も戻る");
    keys(&mut e, "C-c C-u");
    typing(&mut e, 1, "echo a\\b");
    keys(&mut e, "RET");
    assert_eq!(std::fs::read_to_string(t.path("test")).unwrap(), "old\\n2\nold 3\necho a\\\\b\n");
    comint_feed(&mut e, b, &format!("echo a\\b\r\n{PROMPT}"));
    // M-r: 履歴を絞り込んで選ぶ（新しい順）
    keys(&mut e, "M-r");
    assert!(echo_line(&mut e).contains("入力の履歴"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "old");
    keys(&mut e, "RET");
    assert!(text(&e).ends_with("$ old 3"), "{}", text(&e));
    keys(&mut e, "M-p");
    assert!(text(&e).ends_with("$ old\n2"), "M-p は選んだものの前から");
}

#[test]
fn comint_のバッファを閉じるときは尋ねる() {
    let (mut e, b) = comint_ed();
    keys(&mut e, "C-x k RET");
    assert!(e.views[&1].mini.as_ref().unwrap().prompt.contains("のシェルは動いている"));
    typing(&mut e, 1, "y");
    assert!(!e.bufs.contains_key(&b));
}

/// 本物のシェルの出力が、条件を満たすまで待つ
fn comint_wait(e: &mut Editor, what: &str, cond: impl Fn(&Editor) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cond(e) {
        assert!(std::time::Instant::now() < until, "{what} を待ったが来ない:\n{}", text(e));
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.poll_comint();
    }
}

/// 本物のシェルを M-x shell で起動する。ふだんの設定は読ませない（HOME と ZDOTDIR を一時フォルダにする）
fn comint_real(t: &Tmp, program: &str) -> Editor {
    comint_real_in(ed(""), t, program)
}

/// [`comint_real`] と同じ。エディタを渡す（拡張を先に読んでおくとき）
fn comint_real_in(mut e: Editor, t: &Tmp, program: &str) -> Editor {
    e.resize(1, 80, 20);
    e.default_dir = t.0.clone();
    e.comint_files = t.path("integration");
    e.comint_env = vec![
        ("HOME".into(), Some(t.0.clone().into())),
        ("SYAKE_USER_ZDOTDIR".into(), Some(t.0.clone().into())),
        ("HISTFILE".into(), Some(t.path("history").into())),
    ];
    e.global.shell_interactive = program.into();
    keys(&mut e, "M-x");
    typing(&mut e, 1, "shell");
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "*shell*", "{}", echo(&e));
    e
}

/// OSC 133;D で知らされた終了コード
fn comint_ends(e: &Editor) -> Vec<Option<i32>> {
    let b = e.views[&1].buf;
    e.comint_session(b).unwrap().info.lock().unwrap().command_ends.clone()
}

#[cfg(unix)]
fn comint_real_unix(program: &str, prompt_end: &'static str) {
    let t = Tmp::new(&format!("comint-{program}"));
    std::fs::create_dir_all(t.path("sub dir")).unwrap();
    // ふだんの設定（starship のように、プロンプトを毎回作り直す）を読んだうえで、印を足す
    std::fs::write(
        t.path(".bashrc"),
        "alias hello='echo from-user-config'\nPROMPT_COMMAND='PS1=\"custom-$((++n))\\$ \"'\n",
    )
    .unwrap();
    std::fs::write(t.path(".zshrc"), "alias hello='echo from-user-config'\nprecmd() { PS1=\"custom-$((++n))%# \" }\n")
        .unwrap();
    let mut e = comint_real(&t, program);
    comint_wait(&mut e, "プロンプト", |e| text(e).ends_with(prompt_end));
    assert_eq!(e.comint_marked_prompts(e.views[&1].buf), 1, "プロンプトに OSC 133 の印が付く");
    typing(&mut e, 1, "hello");
    keys(&mut e, "RET");
    comint_wait(&mut e, "ふだんの設定", |e| {
        text(e).lines().any(|l| l == "from-user-config") && text(e).ends_with(prompt_end)
    });
    // プロンプトの印: C-a は入力の始まりへ、C-c C-p は前のプロンプトの後ろへ
    typing(&mut e, 1, "xy");
    keys(&mut e, "C-a");
    assert_eq!(e.point(1), text(&e).len() - 2, "{}", text(&e));
    keys(&mut e, "C-c C-p");
    let (p, t2) = (e.point(1), text(&e));
    let line = &t2[t2[..p].rfind('\n').map_or(0, |i| i + 1)..p];
    assert!(line.starts_with("custom-") && line.ends_with(prompt_end), "前のプロンプト: {line:?}");
    keys(&mut e, "M-> C-c C-u");
    typing(&mut e, 1, "echo comint-$((1+2)) 日本語");
    keys(&mut e, "RET");
    comint_wait(&mut e, "出力", |e| text(e).lines().any(|l| l == "comint-3 日本語") && text(e).ends_with(prompt_end));
    typing(&mut e, 1, "cd 'sub dir'; (exit 7)");
    keys(&mut e, "RET");
    comint_wait(&mut e, "終了コード", |e| comint_ends(e).contains(&Some(7)));
    comint_wait(&mut e, "ディレクトリ", |e| e.default_directory(1).ends_with("sub dir"));
    // 入力の履歴、プロンプトの後ろ
    keys(&mut e, "M-p");
    assert!(text(&e).ends_with("(exit 7)"));
    keys(&mut e, "C-c C-u");
    typing(&mut e, 1, "exit");
    keys(&mut e, "RET");
    comint_wait(&mut e, "終わり", |e| text(e).contains(&format!("プロセス {program} は終了した")));
}

#[cfg(unix)]
#[test]
fn comint_で_bash_を動かす() {
    comint_real_unix("bash", "$ ");
}

#[cfg(unix)]
#[test]
fn comint_で_zsh_を動かす() {
    if !std::path::Path::new("/bin/zsh").exists() && !std::path::Path::new("/usr/bin/zsh").exists() {
        eprintln!("zsh が無いので飛ばす");
        return;
    }
    comint_real_unix("zsh", "% ");
}

/// つないだときに、もう出力が溜まっていても、comint-start が先に来る
#[test]
fn 拡張のシェルのフックは始まりから順に来る() {
    let scm = r#"(define notes "")
(define (note! s) (set! notes (string-append notes s "|")))
(add-hook! 'comint-start (lambda (b program) (note! "start")))
(add-hook! 'comint-directory (lambda (b d) (note! "dir")))"#;
    let (mut e, _t) = ext_ed("", scm);
    let s = crate::comint::Session::detached(30, 6);
    s.feed(b"\x1b]7;file://localhost/syake-hook-order\x07$ ");
    e.comint_test_open(1, s);
    e.ext_flush();
    assert_eq!(eval(&mut e, "notes"), "start|dir|");
}

/// 本物のシェルで、拡張のフック（comint-start / -output / -directory / -exit）と shell-cd-here を確かめる
#[cfg(unix)]
fn comint_hooks_unix(program: &str, prompt_end: &'static str) {
    let t = Tmp::new(&format!("comint-hooks-{program}"));
    // ' と $ を含むフォルダ（sh 系では ' ' でくくって渡す）
    let dir = t.path("it's $dir");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "x\n").unwrap();
    std::fs::write(
        t.path("init.scm"),
        r#"(require "syake/shell")
(define notes '())
(define (note! s) (set! notes (cons s notes)))
(add-hook! 'comint-start (lambda (b program) (note! (string-append "start:" program))))
(add-hook! 'comint-output (lambda (b s) (when (string-contains? s "hook-out") (note! "out"))))
(add-hook! 'comint-directory (lambda (b d) (note! (string-append "dir:" d))))
(add-hook! 'comint-exit (lambda (b code) (note! (string-append "exit:" (if code (number->string code) "-")))))
(define (shell-notes) (apply string-append (map (lambda (x) (string-append x "|")) (reverse notes))))"#,
    )
    .unwrap();
    let mut e = ed("");
    e.ext_start_now(vec![t.path("init.scm")]);
    let mut e = comint_real_in(e, &t, program);
    comint_wait(&mut e, "プロンプト", |e| text(e).ends_with(prompt_end));
    let notes_until = |e: &mut Editor, what: &str, want: &dyn Fn(&str) -> bool| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            e.poll_comint();
            e.ext_flush();
            let n = eval(e, "(shell-notes)");
            if want(&n) {
                return n;
            }
            assert!(std::time::Instant::now() < until, "{what} を待ったが来ない: {n}\n{}", text(e));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let n = notes_until(&mut e, "comint-start", &|n| n.starts_with(&format!("start:{program}|")));
    assert!(!n.contains("exit:"), "{n}");
    typing(&mut e, 1, "echo hook-out");
    keys(&mut e, "RET");
    notes_until(&mut e, "comint-output", &|n| n.contains("|out|"));
    // shell-cd-here: ファイルのバッファから、シェルで cd する（' や $ があっても）
    let shell_buf = e.views[&1].buf;
    open(&mut e, &dir.join("a.txt"));
    mx(&mut e, "shell-cd-here");
    assert_eq!(e.views[&1].buf, shell_buf, "{}", echo(&e));
    let want = format!("dir:{}", dir.display());
    notes_until(&mut e, "comint-directory", &|n| n.contains(&want));
    comint_wait(&mut e, "ディレクトリ", |e| e.default_directory(1).ends_with("it's $dir"));
    keys(&mut e, "M->");
    typing(&mut e, 1, "exit 4");
    keys(&mut e, "RET");
    notes_until(&mut e, "comint-exit", &|n| n.ends_with("exit:4|"));
}

#[cfg(unix)]
#[test]
fn 拡張のシェルのフックが_bash_で来る() {
    comint_hooks_unix("bash", "$ ");
}

#[cfg(unix)]
#[test]
fn 拡張のシェルのフックが_zsh_で来る() {
    if !std::path::Path::new("/bin/zsh").exists() && !std::path::Path::new("/usr/bin/zsh").exists() {
        eprintln!("zsh が無いので飛ばす");
        return;
    }
    comint_hooks_unix("zsh", "% ");
}

#[cfg(windows)]
#[test]
fn comint_で_cmd_を動かす() {
    let t = Tmp::new("comint-cmd");
    std::fs::create_dir_all(t.path("sub dir")).unwrap();
    let mut e = comint_real(&t, "cmd.exe");
    comint_wait(&mut e, "プロンプト", |e| text(e).ends_with('>'));
    typing(&mut e, 1, "echo comint-win 日本語");
    keys(&mut e, "RET");
    comint_wait(&mut e, "出力", |e| text(e).lines().any(|l| l == "comint-win 日本語"));
    typing(&mut e, 1, "cd \"sub dir\"");
    keys(&mut e, "RET");
    comint_wait(&mut e, "ディレクトリ", |e| e.default_directory(1).ends_with("sub dir"));
    typing(&mut e, 1, "exit");
    keys(&mut e, "RET");
    comint_wait(&mut e, "終わり", |e| text(e).contains("プロセス cmd.exe は終了した"));
}

/// pwsh は CI だけで動かす（手元では、利用者のプロファイルを読み、PSReadLine の履歴のファイルに書いてしまう）
#[cfg(windows)]
#[test]
fn comint_で_pwsh_を動かす() {
    if std::env::var_os("CI").is_none() {
        eprintln!("CI ではないので飛ばす");
        return;
    }
    let t = Tmp::new("comint-pwsh");
    std::fs::create_dir_all(t.path("sub dir")).unwrap();
    let mut e = comint_real(&t, "pwsh.exe");
    let b = e.views[&1].buf;
    // プロンプトの形はプロファイルで変わる（CI の pwsh は `PS ` を付けない）ので、OSC 133 の印の数で待つ
    let prompts = |e: &Editor, n: usize| e.comint_marked_prompts(b) >= n;
    comint_wait(&mut e, "プロンプト", |e| prompts(e, 1));
    typing(&mut e, 1, "echo comint-pwsh 日本語");
    keys(&mut e, "RET");
    comint_wait(&mut e, "出力", |e| text(e).lines().any(|l| l == "comint-pwsh") && prompts(e, 2));
    typing(&mut e, 1, "cd 'sub dir'; cmd /c exit 7");
    keys(&mut e, "RET");
    comint_wait(&mut e, "終了コード", |e| comint_ends(e).contains(&Some(7)));
    comint_wait(&mut e, "ディレクトリ", |e| e.default_directory(1).ends_with("sub dir"));
    comint_wait(&mut e, "次のプロンプト", |e| prompts(e, 3));
    typing(&mut e, 1, "exit");
    keys(&mut e, "RET");
    comint_wait(&mut e, "終わり", |e| text(e).contains("プロセス pwsh.exe は終了した"));
}

// ---------------------------------------------------------------------------
// 字下げ、括弧の対応、#! での言語の判定
// ---------------------------------------------------------------------------

#[test]
fn ret_と_tab_で字下げする() {
    let t = Tmp::new("indent-rs");
    let (mut e, _) = opened_no_sp(&t, "a.rs", "");
    typing(&mut e, 1, "fn main() {");
    keys(&mut e, "RET");
    typing(&mut e, 1, "let v = vec![");
    keys(&mut e, "RET");
    typing(&mut e, 1, "1,");
    keys(&mut e, "RET");
    typing(&mut e, 1, "];");
    keys(&mut e, "RET");
    typing(&mut e, 1, "}");
    assert_eq!(text(&e), "fn main() {\n    let v = vec![\n        1,\n    ];\n}", "閉じ括弧を打つと字下げし直す");
    // 空白だけの行を残さない
    keys(&mut e, "M-< C-e RET RET");
    assert_eq!(text(&e), "fn main() {\n\n    \n    let v = vec![\n        1,\n    ];\n}");
    // TAB: 崩れた行を直す（ポイントは字下げの後ろへ）
    let (mut e, _) = opened_no_sp(&t, "b.rs", "fn f() {\nx();\n      }\n");
    keys(&mut e, "C-n TAB");
    assert_eq!(text(&e), "fn f() {\n    x();\n      }\n");
    assert_eq!(e.point(1), "fn f() {\n    ".len());
    keys(&mut e, "C-n TAB");
    assert_eq!(text(&e), "fn f() {\n    x();\n}\n", "閉じ括弧は開いた行にそろえる");
    // リージョンの行すべて
    let (mut e, _) = opened_no_sp(&t, "c.rs", "fn f() {\nif x {\ny();\n}\n}\n");
    keys(&mut e, "C-x h TAB");
    assert_eq!(text(&e), "fn f() {\n    if x {\n        y();\n    }\n}\n");
    // 数引数を付けた TAB はタブ（C-u なら 4 つ）
    keys(&mut e, "M-< C-u 1 TAB");
    assert!(text(&e).starts_with("\tfn"), "{}", text(&e));
}

#[test]
fn 字下げの幅は言語と_editorconfig_で決める() {
    let t = Tmp::new("indent-py");
    let (mut e, _) = opened_no_sp(&t, "a.py", "");
    typing(&mut e, 1, "def f(x):");
    keys(&mut e, "RET");
    typing(&mut e, 1, "return x");
    assert_eq!(text(&e), "def f(x):\n    return x", "Python は : の次を深くする");
    let (mut e, _) = opened_no_sp(&t, "a.js", "");
    typing(&mut e, 1, "if (a) {");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "if (a) {\n  ", "JavaScript は 2");
    std::fs::write(t.path(".editorconfig"), "root = true\n[*.ts]\nindent_style = tab\n").unwrap();
    let (mut e, _) = opened_no_sp(&t, "a.ts", "");
    typing(&mut e, 1, "{");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "{\n\t", "editorconfig でタブ");
    // 言語の無いバッファは、これまでどおり
    let (mut e, _) = opened_no_sp(&t, "a.txt", "");
    typing(&mut e, 1, "  {");
    keys(&mut e, "RET TAB");
    assert_eq!(text(&e), "  {\n\t");
    // 設定で切る
    let (mut e, _) = opened_no_sp(&t, "b.rs", "");
    set(&mut e, "editor.electric_indent = false");
    typing(&mut e, 1, "{");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "{\n");
}

/// `text` を config.toml にして、`name` を開いた状態
fn mode_ed(t: &Tmp, conf: &str, name: &str, text: &str) -> Editor {
    std::fs::write(t.path("config.toml"), conf).unwrap();
    std::fs::write(t.path(name), text).unwrap();
    let mut e = ed("");
    e.set_config_paths(vec![t.path("config.toml")]);
    e.find_file(1, &t.path(name), false);
    e
}

#[test]
fn 設定を言語ごとに変える() {
    let t = Tmp::new("mode-conf");
    let conf = "[editor]\nsmartparens = false\n[mode.javascript.editor]\nindent_width = 4\ntab_width = 3\n\
                [mode.javascript.gutter]\nline_numbers = true\n[mode.python.editor]\nindent_tabs = true\nfill_column = 20\n";
    let mut e = mode_ed(&t, conf, "a.js", "\tx\n");
    e.resize(1, 40, 12);
    let first = |e: &mut Editor| -> String { e.render(1).unwrap().0[0].iter().map(|s| s.text.as_str()).collect() };
    assert!(first(&mut e).contains("1"), "行番号: {:?}", first(&mut e));
    assert!(first(&mut e).trim_end().ends_with("1    x"), "行番号の後の空白 1 つと、タブの 3 桁: {:?}", first(&mut e));
    keys(&mut e, "C-x h C-w");
    typing(&mut e, 1, "{");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "{\n    ", "字下げは 4");
    // ほかの言語には効かない
    e.find_file(1, &t.path("b.css"), false);
    assert!(!e.local(1).gutter_line_numbers);
    typing(&mut e, 1, "{");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "{\n  ");
    // タブで字下げするとき、幅を書いていなければ 1 段はタブ 1 つ
    e.find_file(1, &t.path("c.py"), false);
    typing(&mut e, 1, "if x:");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "if x:\n\t");
    keys(&mut e, "C-x h C-w");
    typing(&mut e, 1, "# aaa bbb ccc ddd eee fff ggg");
    keys(&mut e, "M-q");
    assert_eq!(text(&e), "# aaa bbb ccc ddd\n# eee fff ggg", "M-q の桁");
    // 画面の左右に違う言語を出しても、それぞれの設定で描く
    e.find_file(1, &t.path("a.js"), false);
    keys(&mut e, "C-x h C-w");
    typing(&mut e, 1, "\tx");
    keys(&mut e, "C-x 2 C-x o");
    e.find_file(1, &t.path("b.css"), false);
    keys(&mut e, "C-x h C-w");
    typing(&mut e, 1, "\tx");
    let rows: Vec<String> =
        e.render(1).unwrap().0.iter().map(|r| r.iter().map(|s| s.text.as_str()).collect::<String>()).collect();
    let col = |r: &String| r.trim_end().strip_suffix('x').map(|p| p.len());
    let cols: Vec<usize> = rows.iter().filter_map(col).collect();
    assert_eq!(cols.len(), 2, "{rows:?}");
    assert_eq!(cols[1], 8, "CSS は 8 桁: {rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("1") && r.trim_end().ends_with(" x") && !r.contains("        x")),
        "{rows:?}"
    );
    // 設定を変えたら、すぐに効く
    std::fs::write(t.path("config.toml"), "[mode.css.editor]\ntab_width = 2\n").unwrap();
    e.check_config();
    assert_eq!((e.local(1).tab_width, e.local(1).smartparens), (2, true));
}

#[test]
fn モードごとの設定より_editorconfig_を優先する() {
    let t = Tmp::new("mode-ec");
    let ec = "root = true\n[*.js]\nindent_size = 3\n[*.ts]\nindent_style = tab\n[*.css]\nindent_style = space\n";
    std::fs::write(t.path(".editorconfig"), ec).unwrap();
    let conf = "[editor]\nindent_width = 6\nindent_tabs = true\ntab_width = 5\n";
    let mut e = mode_ed(&t, conf, "a.js", "");
    let get = |e: &Editor| (e.local(1).indent_width, e.local(1).indent_tabs, e.local(1).tab_width);
    assert_eq!(get(&e), (3, true, 3), "タブの幅も editorconfig（indent_size と同じ）");
    e.find_file(1, &t.path("b.ts"), false);
    assert_eq!(get(&e), (0, true, 5), "タブとだけ書いてあれば、1 段はタブ 1 つ");
    e.find_file(1, &t.path("c.css"), false);
    assert_eq!(get(&e), (6, false, 5));
    // どこで決めたかを、設定の一覧に見せる
    e.ext_start_now(vec![t.path("init.scm")]);
    e.find_file(1, &t.path("a.js"), false);
    mx(&mut e, "customize");
    let s = text(&e);
    assert!(s.contains("\nバッファ: a.js  モード: javascript\n"), "{s}");
    let lines: Vec<String> = s.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    let after = |head: &str| {
        let i = lines.iter().position(|l| l.starts_with(head)).unwrap_or_else(|| panic!("{head}: {s}"));
        (lines[i].as_str(), lines[i + 1].as_str())
    };
    assert_eq!(after("▸ indent_width "), ("▸ indent_width 6 config.toml:2", "a.js では 3（.editorconfig）"));
    let (tabs, next) = after("▸ indent_tabs ");
    assert_eq!(tabs, "▸ indent_tabs true config.toml:3");
    assert!(next.starts_with("▸ "), "同じ値なら並べない: {next}");
    // 行と設定の対応は、並べた行があってもずれない
    keys(&mut e, "M-< C-s i n d e n t _ t a b s RET TAB");
    let s = text(&e);
    assert!(s.contains("\n    既定は false\n    端末のプロファイルと [mode.<名前>] で変えられる\n"), "{s}");
    keys(&mut e, "TAB M-< C-s a . j s SPC で RET TAB");
    let s = text(&e);
    assert!(s.contains("\n    既定は 8  範囲は 1〜16\n"), "{s}");
    // 一覧から開き直しても、元のバッファのまま。元のバッファを消したら、並べない
    mx(&mut e, "customize");
    assert!(text(&e).contains("a.js では 3"), "{}", text(&e));
    let b = *e.bufs.iter().find(|(_, x)| x.name == "a.js").unwrap().0;
    e.kill_buffer_now(b);
    keys(&mut e, "g");
    assert!(!text(&e).contains("a.js"), "{}", text(&e));
}

#[test]
fn モードの設定と_拡張からの設定() {
    let t = Tmp::new("mode-scm");
    std::fs::write(
        t.path("init.scm"),
        r#"
(define-mode base-mode "Base")
(define-mode todo-mode "Todo" (parent base-mode) (files "*.todo"))
(add-mode-hook! "python" (lambda (b) (set-buffer-setting! b "editor.fill_column" 33)))
"#,
    )
    .unwrap();
    let conf = "[mode.todo-mode.editor]\ntab_width = 3\n[mode.base-mode.editor]\ntab_width = 6\nfill_column = 44\n\
                [mode.calendar-mode.editor]\ntab_width = 2\n[mode.pyton.editor]\ntab_width = 2\n";
    let mut e = mode_ed(&t, conf, "a.py", "");
    assert_eq!(e.local(1).fill_column, 70, "拡張を読む前");
    e.ext_start_now(vec![t.path("init.scm")]);
    e.ext_flush();
    assert_eq!(e.local(1).fill_column, 33, "開いているバッファにも、言語のフックを動かす");
    let b = &e.bufs[&e.buffer_by_name("*Messages*").unwrap()].buf;
    let m = b.slice(0..b.len_bytes());
    assert!(m.contains("言語やモードが無い: pyton (config.toml:8)\n"), "無い名前だけを知らせる: {m}");
    // モードは parent、自分の順
    e.find_file(1, &t.path("x.todo"), false);
    e.ext_flush();
    assert_eq!((e.local(1).tab_width, e.local(1).fill_column), (3, 44));
    // Scheme から読む、変える
    assert_eq!(eval(&mut e, r#"(buffer-setting (current-buffer) "editor.tab_width")"#), "3");
    assert_eq!(eval(&mut e, r#"(buffer-setting (current-buffer) 'colors.theme)"#), "default");
    assert_eq!(eval(&mut e, r#"(buffer-setting (current-buffer) 'lsp.prestart)"#), "(\"rust\")");
    eval(&mut e, r#"(set-buffer-setting! (current-buffer) "editor.tab_width" 7)"#);
    eval(&mut e, r#"(set-buffer-setting! (current-buffer) "editor.smartparens" #f)"#);
    assert_eq!((e.local(1).tab_width, e.local(1).smartparens), (7, false));
    eval(&mut e, r#"(set-buffer-setting! (current-buffer) "editor.tab_width" 'default)"#);
    assert_eq!((e.local(1).tab_width, e.local(1).smartparens), (3, false));
    for (src, want) in [
        (r#"(set-buffer-setting! (current-buffer) "editor.tab_width" 99)"#, "1 から 16 まで"),
        (r#"(set-buffer-setting! (current-buffer) "editor.mouse" #f)"#, "モードごとには変えられない"),
        (r#"(set-buffer-setting! (current-buffer) "no.such" 1)"#, "という設定は無い"),
        (r#"(buffer-setting (current-buffer) "no.such")"#, "という設定は無い"),
    ] {
        let got = eval(&mut e, src);
        assert!(got.contains(want), "{src}: {got}");
    }
    // モードを付け替えたら決め直す
    eval(&mut e, "(set-buffer-mode! (current-buffer) 'base-mode)");
    assert_eq!(e.local(1).tab_width, 6);
    // 行番号の切り替えは、そのバッファだけの設定
    e.find_file(1, &t.path("b.py"), false);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "display-line-numbers-mode\n");
    assert_eq!(eval(&mut e, r#"(buffer-setting (current-buffer) "gutter.line_numbers")"#), "#true");
    e.find_file(1, &t.path("a.py"), false);
    assert_eq!(eval(&mut e, r#"(buffer-setting (current-buffer) "gutter.line_numbers")"#), "#false");
    // 読み直しのときも、無い名前を知らせる
    std::fs::write(t.path("config.toml"), "[mode.rst.editor]\ntab_width = 2\n").unwrap();
    e.check_config();
    assert!(echo(&e).contains("rst (config.toml:1)"), "{}", echo(&e));
}

#[test]
fn ポイントの括弧と対になる括弧に色を付ける() {
    use syake_protocol::msg::style;
    let mut e = ed("f(a, [b]) )");
    let styled = |e: &mut Editor| -> Vec<(String, u8)> {
        let (rows, _) = e.render(1).unwrap();
        rows[0]
            .iter()
            .filter(|s| s.style == style::PAREN_MATCH || s.style == style::PAREN_MISMATCH)
            .map(|s| (s.text.clone(), s.style))
            .collect()
    };
    keys(&mut e, "C-f");
    assert_eq!(styled(&mut e), [("(".into(), style::PAREN_MATCH), (")".into(), style::PAREN_MATCH)], "直後の開き括弧");
    keys(&mut e, "C-e");
    assert_eq!(styled(&mut e), [(")".into(), style::PAREN_MISMATCH)], "対にならない");
    keys(&mut e, "C-b C-b");
    assert_eq!(styled(&mut e), [("(".into(), style::PAREN_MATCH), (")".into(), style::PAREN_MATCH)], "直前の閉じ括弧");
    set(&mut e, "editor.show_paren = false");
    assert!(styled(&mut e).is_empty());
}

#[test]
fn ファイル名で決まらなければ_先頭の_shebang_で言語を決める() {
    let t = Tmp::new("shebang");
    let (e, _) = opened(&t, "tool", "#!/usr/bin/env python3\nprint(1)\n");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("python"));
    // 書いて保存したら決め直す
    let (mut e, _) = opened(&t, "run", "");
    assert!(e.cur(1).lang.is_none());
    typing(&mut e, 1, "#!/bin/sh");
    keys(&mut e, "C-x C-s");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("shellscript"));
}

// ---------------------------------------------------------------------------
// 括弧の自動補完（smartparens）と S 式の移動
// ---------------------------------------------------------------------------

#[test]
fn 開き括弧と引用符を打つと対を入れ_閉じ括弧は飛び越える() {
    let t = Tmp::new("sp-insert");
    let (mut e, _) = opened(&t, "a.rs", "");
    typing(&mut e, 1, "f(");
    assert_eq!((text(&e), e.point(1)), ("f()".into(), 2), "対を入れて、ポイントは間に");
    typing(&mut e, 1, "x");
    typing(&mut e, 1, ")");
    assert_eq!((text(&e), e.point(1)), ("f(x)".into(), 4), "直後が同じ閉じ括弧なら飛び越える");
    typing(&mut e, 1, "\"");
    assert_eq!((text(&e), e.point(1)), ("f(x)\"\"".into(), 5), "引用符も対にする");
    typing(&mut e, 1, "a\"");
    assert_eq!((text(&e), e.point(1)), ("f(x)\"a\"".into(), 7), "引用符も飛び越える");
    // 空の対の中の DEL は、両方を消す
    typing(&mut e, 1, "[");
    assert_eq!(text(&e), "f(x)\"a\"[]");
    keys(&mut e, "DEL");
    assert_eq!((text(&e), e.point(1)), ("f(x)\"a\"".into(), 7), "空の対は両方消す");
    keys(&mut e, "DEL");
    assert_eq!(text(&e), "f(x)\"a", "ふつうの DEL は 1 文字");
}

#[test]
fn 対を入れないとき() {
    let t = Tmp::new("sp-inhibit");
    // 直後が語の文字
    let (mut e, _) = opened(&t, "a.rs", "abc\n");
    typing(&mut e, 1, "(");
    assert_eq!(text(&e), "(abc\n", "直後が語の文字なら対にしない");
    // Rust の ' はライフタイムなので対にしない。エスケープの直後も
    let (mut e, _) = opened(&t, "b.rs", "");
    typing(&mut e, 1, "'a");
    assert_eq!(text(&e), "'a");
    typing(&mut e, 1, " \\\"");
    assert_eq!(text(&e), "'a \\\"", "エスケープ（\\）の直後は対にしない");
    // 文字列の中の引用符（構文木が無ければ、行の先頭からの走査で見分ける）
    let (mut e, _) = opened(&t, "c.rs", "let s = \" a\n");
    keys(&mut e, "C-e");
    typing(&mut e, 1, "\"");
    assert_eq!(text(&e), "let s = \" a\"\n", "文字列の中では対にしない");
    // Markdown は ` だけを対にする（" と ' はふつうの引用符）
    let (mut e, _) = opened(&t, "a.md", "");
    typing(&mut e, 1, "\"a\" `");
    assert_eq!(text(&e), "\"a\" ``");
    // 数引数を付けたときは、そのまま入れる
    let (mut e, _) = opened(&t, "e.rs", "");
    keys(&mut e, "C-u 3");
    typing(&mut e, 1, "(");
    assert_eq!(text(&e), "(((");
    // 設定で切る
    let (mut e, _) = opened(&t, "d.rs", "");
    set(&mut e, "editor.smartparens = false");
    typing(&mut e, 1, "(");
    assert_eq!(text(&e), "(");
}

#[test]
fn 言語の無いバッファでは括弧だけを対にする() {
    let t = Tmp::new("sp-text");
    // まだ無いファイルでも、あるファイルでも同じ
    let mut e = ed("");
    open(&mut e, &t.path("new.txt"));
    typing(&mut e, 1, "a (b");
    assert_eq!((text(&e), e.point(1)), ("a (b)".into(), 4));
    typing(&mut e, 1, ") [");
    assert_eq!(text(&e), "a (b) []", "閉じ括弧は飛び越える");
    keys(&mut e, "DEL");
    assert_eq!(text(&e), "a (b) ", "空の対は両方消す");
    // 引用符は、ふつうの文章の記号なので対にしない
    typing(&mut e, 1, "\"x\" '");
    assert_eq!(text(&e), "a (b) \"x\" '");
    keys(&mut e, "DEL");
    assert_eq!(text(&e), "a (b) \"x\" ");
    let (mut e, _) = opened(&t, "old.txt", "abc\n");
    keys(&mut e, "C-SPC C-e");
    typing(&mut e, 1, "{");
    assert_eq!(text(&e), "{abc}\n", "リージョンを囲む");
    // 対の中の RET は、字下げをしないので、ただの改行
    let (mut e, _) = opened(&t, "ret.txt", "");
    typing(&mut e, 1, "{");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "{\n}");
    // 拡張が作った専用のバッファでは働かない。拡張のモードを付けたファイルでは働く
    let (mut e, _t) = ext_ed("", r#"(define-mode! "m" "M" '())"#);
    eval(&mut e, r#"(let ([b (get-buffer-create "*x*")]) (switch-to-buffer! b) (set-buffer-mode! b "m"))"#);
    typing(&mut e, 1, "(");
    assert_eq!(text(&e), "(");
    open(&mut e, &t.path("mode.txt"));
    eval(&mut e, r#"(set-buffer-mode! (current-buffer) "m")"#);
    typing(&mut e, 1, "(");
    assert_eq!(text(&e), "()");
}

#[test]
fn 構文木があれば_コメントの中かどうかを構文木で見分ける() {
    let t = Tmp::new("sp-syntax");
    let mut e = ed("");
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    let p = t.path("a.rs");
    // 行をまたぐコメントは、行の走査では分からない（構文木で分かる）
    std::fs::write(&p, "fn f() {\n    /* a\n    b */\n}\n").unwrap();
    open(&mut e, &p);
    e.wait_syntax();
    keys(&mut e, "C-n C-n C-e C-b C-b");
    typing(&mut e, 1, "\"");
    assert_eq!(text(&e), "fn f() {\n    /* a\n    b \"*/\n}\n", "コメントの中では対にしない");
}

#[test]
fn リージョンがあれば囲み_対の中の_ret_は行を開く() {
    let t = Tmp::new("sp-wrap");
    let (mut e, _) = opened(&t, "a.rs", "abc\n");
    keys(&mut e, "C-SPC C-f C-f C-f");
    typing(&mut e, 1, "(");
    assert_eq!((text(&e), e.point(1)), ("(abc)\n".into(), 4), "リージョンを囲み、ポイントは中身の端");
    assert!(!e.cur(1).mark_active, "リージョンは解く");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "abc\n", "囲んだのを 1 回の undo で戻す");
    // 対の中の RET は、間に行を開いて字下げする
    let (mut e, _) = opened(&t, "b.rs", "");
    typing(&mut e, 1, "fn f() {");
    assert_eq!(text(&e), "fn f() {}", "丸括弧は飛び越え、波括弧は対にする");
    keys(&mut e, "RET");
    assert_eq!((text(&e), lc(&e)), ("fn f() {\n    \n}".into(), (1, 4)), "間に行を開く");
}

#[test]
fn 括弧の上で_パーセントを打つと対になる括弧へ飛ぶ() {
    let mut e = ed("f(a, [b]) x\n");
    keys(&mut e, "C-f");
    typing(&mut e, 1, "%");
    assert_eq!((text(&e), e.point(1)), ("f(a, [b]) x\n".into(), 8), "開き括弧から閉じ括弧へ");
    typing(&mut e, 1, "%");
    assert_eq!(e.point(1), 1, "もう一度打つと戻る");
    assert_eq!(e.mark(1), Some(8), "飛ぶ前にマークを置く（C-u C-SPC で戻れる）");
    keys(&mut e, "C-f C-f C-f C-f");
    typing(&mut e, 1, "%");
    assert_eq!(e.point(1), 7, "[ から ] へ");
    // 括弧の上でなければ、ふつうに入れる
    keys(&mut e, "C-e");
    typing(&mut e, 1, "%");
    assert_eq!(text(&e), "f(a, [b]) x%\n");
    // 数引数を付けた % と C-q % は、いつも入れる
    keys(&mut e, "M-< C-f C-u 2");
    typing(&mut e, 1, "%");
    assert_eq!(text(&e), "f%%(a, [b]) x%\n");
    keys(&mut e, "C-q");
    typing(&mut e, 1, "%");
    assert_eq!(text(&e), "f%%%(a, [b]) x%\n", "C-q % はそのまま入れる");
    // 対にならなければ、知らせるだけ（文字は入れない）
    let mut e = ed("a(b\n");
    keys(&mut e, "C-f");
    typing(&mut e, 1, "%");
    assert_eq!((text(&e), echo(&e)), ("a(b\n".into(), "対になる括弧が無い".into()));
    // M-x でも飛べる
    let mut e = ed("(a)\n");
    mx(&mut e, "goto-matching-paren");
    assert_eq!(e.point(1), 2);
    // 設定で切る
    let mut e = ed("(a)\n");
    set(&mut e, "editor.percent_match = false");
    typing(&mut e, 1, "%");
    assert_eq!(text(&e), "%(a)\n");
}

#[test]
fn s_式を移動して_kill_して_入れ替える() {
    let t = Tmp::new("sexp");
    let src = "(define (f x)\n  (+ x 1))\n";
    let (mut e, _) = opened(&t, "a.scm", src);
    keys(&mut e, "M-< C-M-f");
    assert_eq!(e.point(1), 24, "いちばん外の括弧の組を飛び越える");
    keys(&mut e, "C-M-b");
    assert_eq!(e.point(1), 0);
    keys(&mut e, "C-M-d");
    assert_eq!(e.point(1), 1, "括弧の中へ");
    keys(&mut e, "C-M-f");
    assert_eq!(e.point(1), 7, "記号（define）");
    keys(&mut e, "C-M-n");
    assert_eq!(e.point(1), 13, "次の括弧の組（f x）");
    keys(&mut e, "C-M-n");
    assert_eq!(e.point(1), 23, "次の括弧の組（+ x 1）");
    keys(&mut e, "C-M-u");
    assert_eq!(e.point(1), 0, "外の括弧へ");
    keys(&mut e, "C-M-p");
    assert_eq!(echo(&e), "前の括弧が無い");
    // kill と mark
    keys(&mut e, "M-< C-M-d C-M-f C-M-f C-f C-M-k");
    assert_eq!(text(&e), "(define (f x)\n)\n", "ポイントから S 式の末尾まで（前の空白も）");
    keys(&mut e, "C-y M-< C-M-SPC");
    assert_eq!((e.mark(1), e.point(1)), (Some(24), 0), "次の S 式をリージョンに");
    assert!(e.cur(1).mark_active);
    // 入れ替える
    let (mut e, _) = opened(&t, "b.scm", "(a b)\n");
    keys(&mut e, "M-< C-f C-f C-M-t");
    assert_eq!((text(&e), e.point(1)), ("(b a)\n".into(), 4));
    keys(&mut e, "C-M-t");
    assert_eq!(text(&e), "(a b)\n", "後ろに S 式が無ければ、前の 2 つを入れ替える");
    keys(&mut e, "M-< C-M-t");
    assert_eq!(echo(&e), "これ以上 S 式が無い", "前に S 式が無い");
}

// ---------------------------------------------------------------------------
// 拡張（Steel。§4-5）
// ---------------------------------------------------------------------------

/// init.scm を書いて、拡張を読んだエディタ（Engine はいまのスレッドで作る）
fn ext_ed(text: &str, scm: &str) -> (Editor, Tmp) {
    let t = Tmp::new(&format!("ext-{}", std::thread::current().name().unwrap_or("x").replace("::", "-")));
    std::fs::write(t.path("init.scm"), scm).unwrap();
    let mut e = ed(text);
    e.ext_start_now(vec![t.path("init.scm"), t.path("project-init.scm")]);
    (e, t)
}

/// 裏で作っている Engine を待って読む
fn ext_wait(e: &mut Editor) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    e.ext_check();
    while e.ext.building() {
        assert!(std::time::Instant::now() < until, "Engine ができない");
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.poll_ext();
    }
}

fn mx(e: &mut Editor, name: &str) {
    keys(e, "M-x");
    typing(e, 1, name);
    keys(e, "RET");
}

fn eval(e: &mut Editor, src: &str) -> String {
    keys(e, "M-:");
    typing(e, 1, src);
    keys(e, "RET");
    echo(e)
}

const DUP: &str = r#"
(define (current-line) (buffer-substring (line-beginning-position) (line-end-position)))
(define-command! "dup-line" "行を複製する"
  (lambda ()
    (let ([t (current-line)])
      (goto-char! (line-end-position))
      (insert! (string-append "\n" t))
      (message (string-append "複製した: " t)))))
"#;

#[test]
fn 拡張のコマンドを_m_x_とキーから呼び_1_回の_undo_で戻す() {
    let (mut e, _t) = ext_ed("あいう\nxyz", DUP);
    mx(&mut e, "dup-line");
    assert_eq!(text(&e), "あいう\nあいう\nxyz");
    assert_eq!(echo(&e), "複製した: あいう");
    assert_eq!(e.point(1), "あいう\nあいう".len());
    // 設定の [keys] で、拡張のコマンドに割り当てる
    let k = keymap::parse_keys("C-c d").unwrap();
    e.keymap.set(&k, Some(keymap::Bound::from_name("dup-line"))).unwrap();
    keys(&mut e, "C-c d");
    assert_eq!(text(&e), "あいう\nあいう\nあいう\nxyz");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "あいう\nあいう\nxyz", "1 回の undo で、コマンドの編集をまとめて戻す");
    // describe-key と M-x の候補
    keys(&mut e, "C-h k C-c d");
    assert_eq!(echo(&e), "C-c d は dup-line: 行を複製する");
    keys(&mut e, "M-x");
    typing(&mut e, 1, "dup-li");
    let shown = screen(&mut e).join("\n");
    assert!(shown.contains("dup-line"), "{shown}");
    keys(&mut e, "C-g");
    // 無いコマンド
    let k = keymap::parse_keys("C-c z").unwrap();
    e.keymap.set(&k, Some(keymap::Bound::from_name("no-such"))).unwrap();
    keys(&mut e, "C-c z");
    assert_eq!(echo(&e), "no-such というコマンドは無い");
}

#[test]
fn バッファの一部を読み取り専用にする() {
    let (mut e, _t) = ext_ed("abc\nRO\nxyz\n", "");
    let ro = "読み取り専用の所は変えられない";
    // 「RO」の行（改行まで）を読み取り専用にする
    eval(&mut e, "(put-read-only! 4 7)");
    assert_eq!(
        eval(&mut e, "(list (read-only-at? 3) (read-only-at? 4) (read-only-at? 6) (read-only-at? 7))"),
        "(#false #true #true #false)"
    );
    // 中に入れる、消す、リージョンを切り取るのは断り、ポイントも動かさない
    e.set_point(1, 5);
    typing(&mut e, 1, "x");
    assert_eq!((text(&e), echo(&e), e.point(1)), ("abc\nRO\nxyz\n".into(), ro.into(), 5));
    keys(&mut e, "C-a C-k");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("abc\nRO\nxyz\n", ro));
    e.set_point(1, 0);
    keys(&mut e, "C-SPC C-n C-n C-w");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("abc\nRO\nxyz\n", ro));
    // 前の端には入れられ、後ろの端（次の行の頭）は断る（emacs の既定の粘り）
    e.set_point(1, 4);
    typing(&mut e, 1, "y");
    assert_eq!(text(&e), "abc\nyRO\nxyz\n");
    e.set_point(1, 8);
    typing(&mut e, 1, "z");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("abc\nyRO\nxyz\n", ro));
    // 外は変えられる
    keys(&mut e, "C-e");
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), "abc\nyRO\nxyz!\n");
    // undo が範囲を変えるなら、undo もしない（「y」を読み取り専用にしてから戻す）
    eval(&mut e, "(put-read-only! 4 5)");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "abc\nyRO\nxyz\n");
    keys(&mut e, "C-/");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("abc\nyRO\nxyz\n", ro));
    // 拡張の編集も断る。with-inhibit-read-only の中なら変える（呼び出しの後は戻る）
    assert_eq!(eval(&mut e, "(begin (goto-char! 6) (insert! \"e\"))"), ro);
    eval(&mut e, "(with-inhibit-read-only (goto-char! 6) (insert! \"e\"))");
    assert_eq!(text(&e), "abc\nyReO\nxyz\n");
    assert_eq!(eval(&mut e, "(inhibit-read-only?)"), "#false");
    // 一部を外す、すべて外す
    eval(&mut e, "(remove-read-only! 5 7)");
    assert_eq!(eval(&mut e, "(list (read-only-at? 4) (read-only-at? 5) (read-only-at? 7))"), "(#true #false #true)");
    eval(&mut e, "(clear-read-only!)");
    e.set_point(1, 5);
    typing(&mut e, 1, "w");
    assert_eq!(text(&e), "abc\nywReO\nxyz\n");
}

#[test]
fn エージェントの編集も読み取り専用の所を断る() {
    let t = Tmp::new("mcp-guard");
    let mut e = mcp_ed(&t);
    // 「two」（改行は含めない）
    e.cur_mut(1).buf.protect(4..7, syake_buffer::Sticky::default());
    let err =
        mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "two", "new_string": "2" }))
            .unwrap_err();
    assert!(err.contains("読み取り専用"), "{err}");
    mcp(&mut e, "edit_buffer", serde_json::json!({ "file": "a.txt", "old_string": "three", "new_string": "3" }))
        .unwrap();
    assert_eq!(text(&e), "one\ntwo\n3\n");
}

#[test]
fn 拡張の式を_m_colon_で評価する() {
    let (mut e, _t) = ext_ed("abc", "");
    assert_eq!(eval(&mut e, "(+ 1 2)"), "3");
    assert_eq!(eval(&mut e, "(buffer-name (current-buffer))"), "t");
    eval(&mut e, "(begin (goto-char! 1) (insert! \"日本\"))");
    assert_eq!(text(&e), "a日本bc");
    assert_eq!(e.point(1), 1 + "日本".len());
    // 位置を確かめる
    assert_eq!(eval(&mut e, "(goto-char! -1)"), "位置 -1 はバッファの範囲の外（0〜9）");
    assert!(eval(&mut e, "(goto-char! 2)").contains("位置 2 は文字の境界ではない"), "{}", echo(&e));
    assert_eq!(eval(&mut e, "(forward-chars 1 2)"), (1 + "日本".len()).to_string());
    // 見つからない名前は、場所つきで
    let m = eval(&mut e, "(no-such-function)");
    assert!(m.contains("FreeIdentifier") || m.contains("no-such-function"), "{m}");
}

#[test]
fn 拡張の正規表現_anchor_ほかのバッファ() {
    let (mut e, _t) = ext_ed("foo=1 日本=22 bar=333", "");
    assert_eq!(eval(&mut e, "(search-forward \"(\\\\p{Han}+)=(\\\\d+)\")"), "foo=1 日本=22".len().to_string());
    assert_eq!(eval(&mut e, "(match-string 1)"), "日本");
    assert_eq!(eval(&mut e, "(match-string 2)"), "22");
    assert_eq!(eval(&mut e, "(search-forward \"nothing\")"), "#false");
    assert_eq!(eval(&mut e, "(search-backward \"o=\")"), "2");
    // Anchor は編集してもずれない。save-excursion はポイントを戻す
    eval(&mut e, "(define a (make-anchor 4))");
    eval(&mut e, "(save-excursion (goto-char! 0) (insert! \"[\"))");
    assert_eq!(e.point(1), 3, "ポイントは「[」の分だけ後ろへ（Anchor で戻す）");
    assert_eq!(eval(&mut e, "(anchor-pos a)"), "5");
    eval(&mut e, "(delete-anchor! a)");
    assert!(eval(&mut e, "(anchor-pos a)").contains("この Anchor は消された"));
    // ほかのバッファを編集する（そのバッファの undo は、別に区切る）
    let other = e.create_buffer("other", Buffer::from_text("x"));
    eval(&mut e, "(with-current-buffer (get-buffer \"other\") (goto-char! (point-max)) (insert! \"yz\"))");
    assert_eq!(e.bufs[&other].buf.text(), "xyz");
    assert_eq!(text(&e), "[foo=1 日本=22 bar=333", "表示しているバッファは変えない");
    e.bufs.get_mut(&other).unwrap().read_only = true;
    assert!(
        eval(&mut e, "(with-current-buffer (get-buffer \"other\") (insert! \"!\"))").contains("other は読み取り専用")
    );
}

#[test]
fn 拡張のエラーと読み直し() {
    let (mut e, t) = ext_ed("", DUP);
    assert!(e.ext_has_command("dup-line"));
    // 書き換えて保存すれば、Engine を作り直して読み直す
    std::fs::write(t.path("init.scm"), "(define-command! \"hello\" \"挨拶\" (lambda () (insert! \"hi\")))").unwrap();
    ext_wait(&mut e);
    assert_eq!(echo(&e), "拡張を読み直した（init.scm）");
    assert!(e.ext_has_command("hello"));
    assert!(!e.ext_has_command("dup-line"), "前の Engine の定義は残らない");
    // エラーなら、前の拡張のまま
    std::fs::write(t.path("init.scm"), "(define-command! \"bye\" \"\" (lambda () 1))\n(oops\n").unwrap();
    ext_wait(&mut e);
    assert!(echo(&e).starts_with("拡張のエラー（前の拡張のまま）"), "{}", echo(&e));
    assert!(e.ext_has_command("hello") && !e.ext_has_command("bye"));
    let messages = e.bufs[&e.buffer_by_name(MESSAGES).unwrap()].buf.text();
    assert!(messages.contains("init.scm"), "*Messages* にはファイルと位置を残す: {messages}");
    // コマンドの中のエラー
    std::fs::write(t.path("init.scm"), "(define-command! \"bad\" \"\" (lambda () (car '())))").unwrap();
    ext_wait(&mut e);
    mx(&mut e, "bad");
    assert!(echo(&e).starts_with("init.scm:1:"), "エラーはファイルと位置つきの 1 行で: {}", echo(&e));
    // ファイルを消せば、拡張を外す
    std::fs::remove_file(t.path("init.scm")).unwrap();
    ext_wait(&mut e);
    assert_eq!(echo(&e), "拡張を外した");
    assert!(!e.ext_has_command("bad"));
}

#[test]
fn 拡張の無限ループを_c_g_で止める() {
    let (mut e, _t) =
        ext_ed("", "(define (spin n) (spin (+ n 1)))\n(define-command! \"spin\" \"\" (lambda () (spin 0)))");
    let ctl = e.ext.ctl.clone();
    let h = std::thread::spawn(move || {
        // 動き始めるまで待って止める
        for _ in 0..1000 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            if ctl.interrupt(1, 7) {
                return true;
            }
        }
        false
    });
    mx(&mut e, "spin");
    assert!(h.join().unwrap(), "動いている間に止められる");
    assert!(echo(&e).starts_with("C-g で中断した"), "{}", echo(&e));
    let r = e.take_ext_interrupted();
    assert_eq!((r.len(), r[0].0, r[0].1), (1, 1, 7), "C-g を送ったクライアントに答える");
    // 止めた後も使える
    assert_eq!(eval(&mut e, "(+ 40 2)"), "42");
}

#[test]
fn プロジェクトの拡張は信頼するまで読まない() {
    let t = Tmp::new("ext-trust");
    std::fs::write(t.path("init.scm"), "(define-command! \"user-cmd\" \"\" (lambda () 1))").unwrap();
    std::fs::create_dir_all(t.path(".syake")).unwrap();
    std::fs::write(t.path(".syake/init.scm"), "(define-command! \"project-cmd\" \"\" (lambda () 1))").unwrap();
    let mut e = ed("");
    e.config_paths = vec![t.path("config.toml"), t.path(".syake/config.toml")];
    e.ext_start_now(vec![t.path("init.scm"), t.path(".syake/init.scm")]);
    assert!(e.ext_has_command("user-cmd"));
    assert!(!e.ext_has_command("project-cmd"));
    assert!(echo(&e).contains("信頼するまで読まない"), "{}", echo(&e));
    mx(&mut e, "trust-project");
    typing(&mut e, 1, "y");
    ext_wait(&mut e);
    assert!(e.ext_has_command("project-cmd"));
}

#[test]
fn 拡張のフック_保存の前と後_開いた後_言語() {
    let (mut e, t) = ext_ed(
        "",
        r#"
(define events '())
(define (note s) (set! events (cons s events)))
;; 保存の前に、行末の空白を消す（ここでの編集も保存する）
(add-hook! 'before-save
  (lambda (b)
    (save-excursion
      (goto-char! 0)
      (let loop ()
        (when (search-forward "[ \t]+$")
          (delete-region! (match-beginning 0) (match-end 0))
          (loop))))))
(add-hook! "after-save" (lambda (b) (note (string-append "saved " (buffer-name b)))))
(add-hook! 'after-open-hook (lambda (b) (note (string-append "opened " (buffer-name b)))))
(add-hook! 'after-mode-change (lambda (b lang) (note (if lang lang "none"))))
(define-command! "show-log" "" (lambda () (message (apply string-append (reverse events)))))
"#,
    );
    let f = t.path("a.rs");
    std::fs::write(&f, "fn main() {}\n").unwrap();
    e.find_file(1, &f, false);
    e.ext_flush();
    keys(&mut e, "C-e");
    typing(&mut e, 1, " x  ");
    keys(&mut e, "C-x C-s");
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "fn main() {} x\n",
        "保存の前のフックで、行末の空白を消してから書く"
    );
    assert!(!e.cur(1).buf.is_modified(), "フックの編集も保存した");
    mx(&mut e, "show-log");
    assert_eq!(echo(&e), "rustopened a.rssaved a.rs");
    assert!(eval(&mut e, "(add-hook! 'no-such (lambda () 1))").contains("no-such というフックは無い"));
}

#[test]
fn 拡張がシェルのフックとキーとホスト関数を使う() {
    let (mut e, _t) = ext_ed(
        "",
        r#"
(define notes '())
(define (note! s) (set! notes (cons s notes)))
(add-hook! 'comint-start
  (lambda (b program)
    (note! (string-append "start:" program))
    (set-buffer-mode! b "my-shell")))
(add-hook! 'comint-input (lambda (b s) (note! (string-append "in:" s))))
(add-hook! 'comint-output (lambda (b s) (note! "out")))
(add-hook! 'comint-exit
  (lambda (b code) (note! (string-append "exit:" (if code (number->string code) "-")))))
(define-command! "shell-notes" ""
  (lambda () (message (apply string-append (map (lambda (x) (string-append x " ")) (reverse notes))))))
(define-command! "shell-peek" ""
  (lambda ()
    (message (string-append (if (shell-buffer? (current-buffer)) "shell" "-")
                            " " (or (comint-program (current-buffer)) "-")
                            " " (if (comint-running? (current-buffer)) "run" "stop")
                            " [" (comint-input) "]"
                            " " (number->string (length (or (comint-history (current-buffer)) '())))))))
(define-command! "shell-run-echo" ""
  (lambda () (set-comint-input! "echo x") (comint-send-input)))
(define-command! "shell-ctrl-c" "" (lambda () (comint-send-control (current-buffer) #\c)))
(define-mode! "my-shell" "" '(("C-c e" "shell-run-echo") ("C-c b" "shell-ctrl-c")))
"#,
    );
    e.resize(1, 40, 10);
    let b = e.comint_test_open(1, crate::comint::Session::detached(30, 6));
    comint_feed(&mut e, b, PROMPT);
    e.ext_flush();
    // API: シェルのバッファを覗く
    mx(&mut e, "shell-peek");
    assert_eq!(echo(&e), "shell test run [] 0");
    // 拡張のモードのキー（組み込みの comint のキーより先に引く）から、入力を書いて送る
    keys(&mut e, "C-c e");
    assert_eq!(comint_sent(&e, b), "echo x\r");
    assert_eq!(text(&e), "$ echo x");
    comint_feed(&mut e, b, "echo x\r\n\x1b]133;C\x07x\r\n\x1b]133;D;0\x07$ ");
    // Ctrl-C を送る
    keys(&mut e, "C-c b");
    assert_eq!(comint_sent(&e, b), "\x03");
    // Ctrl-\（Unix の SIGQUIT）なども送れる
    eval(&mut e, r#"(comint-send-control (current-buffer) #\\)"#);
    assert_eq!(comint_sent(&e, b), "\x1c");
    // 終わったら、終了コードを渡す
    e.comint_session(b).unwrap().info.lock().unwrap().exited =
        Some(syake_pty::ExitStatus { code: Some(3), closed_by_us: false });
    e.poll_comint();
    e.ext_flush();
    mx(&mut e, "shell-notes");
    assert_eq!(echo(&e), "start:test out in:echo x out exit:3 ");
    // 終わったシェルでは、送るものはエラーになる（履歴には残っている）
    mx(&mut e, "shell-peek");
    assert_eq!(echo(&e), "shell test stop [] 1");
    mx(&mut e, "shell-ctrl-c");
    assert!(echo(&e).contains("シェルは動いていない"), "{}", echo(&e));
}

#[test]
fn 同梱のシェルの拡張で_履歴を選べる() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 40, 10);
    eval(&mut e, r#"(require "syake/shell") (shell-setup-keys!)"#);
    let b = e.comint_test_open(1, crate::comint::Session::detached(30, 6));
    comint_feed(&mut e, b, PROMPT);
    e.ext_flush();
    typing(&mut e, 1, "echo hi");
    keys(&mut e, "RET");
    comint_feed(&mut e, b, "echo hi\r\n\x1b]133;C\x07hi\r\n\x1b]133;D;0\x07$ ");
    // shell-mode は重ねて付けるので、主なモードは空いたまま。M-x shell-mode で付け外しできる（autoload）
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
    assert_eq!(eval(&mut e, "(car (minor-modes (current-buffer)))"), "shell-mode");
    // C-c C-l（shell-mode）: 履歴を選んで入力にする
    keys(&mut e, "C-c C-l");
    assert!(screen_trim(&mut e).iter().any(|r| r.contains("履歴:")), "{:?}", screen_trim(&mut e));
    keys(&mut e, "RET");
    assert_eq!(text(&e), "$ echo hi\nhi\n$ echo hi");
    // パスの切り出し
    assert_eq!(eval(&mut e, r#"(shell-dirname "/a/b/c.txt")"#), "/a/b");
    assert_eq!(eval(&mut e, r#"(shell-dirname "C:\\a\\b.txt")"#), "C:\\a");
    assert_eq!(eval(&mut e, r#"(shell-dirname "c.txt")"#), "#false");
    // cd に渡すパスのくくり方（シェルごと）
    assert_eq!(eval(&mut e, r#"(shell-cd-command "/a/it's $x" "/bin/zsh")"#), r#"cd '/a/it'\''s $x'"#);
    assert_eq!(
        eval(&mut e, r#"(shell-cd-command "C:\\a b\\it's" "C:\\Program Files\\PowerShell\\7\\pwsh.exe")"#),
        r#"cd 'C:\a b\it''s'"#
    );
    assert_eq!(eval(&mut e, r#"(shell-cd-command "D:\\a b" "C:\\Windows\\System32\\CMD.EXE")"#), r#"cd /d "D:\a b""#);
    assert_eq!(eval(&mut e, r#"(shell-cd-command "D:\\ab" "nyagos")"#), r#"cd D:\ab"#);
    // shell-cd-here: ファイルのバッファから、シェルに切り替えて cd を送る
    let d = _t.path("sub dir");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.txt"), "x\n").unwrap();
    open(&mut e, &d.join("a.txt"));
    comint_sent(&e, b);
    mx(&mut e, "shell-cd-here");
    assert_eq!(e.views[&1].buf, b, "{}", echo(&e));
    assert_eq!(comint_sent(&e, b), format!("cd '{}'\r", d.display()));
}

/// `;;;###autoload` を付けた define-minor-mode は、読む前から M-x で付け外しできる
#[test]
fn 重ねて付けるモードも_m_x_で初めて呼んだときに読む() {
    let (mut e, _t) = ext_ed("", "");
    let doc = "モードを付け外しする: シェルのバッファ（M-x shell）で、入力の履歴を選ぶキーを足す。";
    assert_eq!(eval(&mut e, r#"(command-doc "shell-mode")"#), doc);
    mx(&mut e, "shell-mode");
    assert_eq!(echo(&e), "shell-mode を付けた");
    assert_eq!(eval(&mut e, r#"(command-doc "shell-mode")"#), doc);
    keys(&mut e, "C-c C-l");
    assert_eq!(echo(&e), "入力の履歴は無い");
}

#[test]
fn 拡張のミニバッファの_候補と既定値と履歴の名前() {
    let (mut e, t) = ext_ed(
        "",
        r#"
(define-command! "pick-fruit" ""
  (lambda ()
    (completing-read "果物: " '(("りんご" . "赤い") ("みかん" "黄色い") "ぶどう")
                     (lambda (s) (insert! (string-append "[" s "]")))
                     '(history . "fruit")
                     '(category . "fruit"))))
(define-command! "ask-free" ""
  (lambda ()
    (read-string "好きに: " (lambda (s) (insert! s))
                 '(initial . "あ") '(default . "既定") '(history . "free"))))
(define-command! "ask-any" ""
  (lambda ()
    (completing-read "どれでも: " '("あ" "い") (lambda (s) (insert! s)) '(require-match . #f))))
"#,
    );
    e.minibuffer_history_dir = Some(t.0.clone());
    // 候補の注記（("名前" . "注記") も ("名前" "注記") も）
    mx(&mut e, "pick-fruit");
    let rows = screen_trim(&mut e);
    assert!(rows.iter().any(|r| r.contains("りんご") && r.contains("赤い")), "{rows:?}");
    typing(&mut e, 1, "みかん");
    let rows = screen_trim(&mut e);
    assert!(rows.iter().any(|r| r.contains("みかん") && r.contains("黄色い")), "{rows:?}");
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, "ぶ");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "[ぶどう]");
    // 初めの入力と、空のまま RET の既定値
    mx(&mut e, "ask-free");
    assert!(screen_trim(&mut e).iter().any(|r| r.contains("好きに: あ")), "{:?}", screen_trim(&mut e));
    keys(&mut e, "C-a C-k RET");
    assert_eq!(text(&e), "[ぶどう]既定");
    // require-match を外せば、候補に無い入力も通る
    mx(&mut e, "ask-any");
    typing(&mut e, 1, "う");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "[ぶどう]既定う");
    // 履歴は種類ごとのファイルに残る（組み込みの種類と混ざらないように ext- を付ける）
    assert_eq!(std::fs::read_to_string(t.path("ext-fruit")).unwrap(), "ぶどう\n");
    assert_eq!(std::fs::read_to_string(t.path("ext-free")).unwrap(), "既定\n");
    assert_eq!(std::fs::read_to_string(t.path("ext")).unwrap(), "う\n");
}

#[test]
fn 拡張がミニバッファの候補に注記を付ける() {
    let (mut e, _t) = ext_ed(
        "",
        r#"
(set-annotation-function! 'buffer (lambda (name) (string-append "<" name ">")))
(define-command! "boom" "" (lambda () (set-annotation-function! 'command (lambda (n) (car '())))))
"#,
    );
    keys(&mut e, "C-x b");
    let rows = screen_trim(&mut e);
    assert!(rows.iter().any(|r| r.contains("*scratch*") && r.contains("<*scratch")), "{rows:?}");
    keys(&mut e, "C-g");
    // 注記の関数がエラーになったら、そのカテゴリの注記を外して知らせる（描けなくならない）
    mx(&mut e, "boom");
    keys(&mut e, "M-x");
    let rows = screen_trim(&mut e);
    assert!(echo(&e).contains("注記の関数のエラー"), "{}", echo(&e));
    assert!(rows.iter().any(|r| r.contains("boom")), "{rows:?}");
    keys(&mut e, "C-g");
    // バッファの注記は、そのまま使える
    keys(&mut e, "C-x b");
    assert!(screen_trim(&mut e).iter().any(|r| r.contains("<*scratch")), "{:?}", screen_trim(&mut e));
}

#[test]
fn 拡張のミニバッファのキーとフック() {
    let (mut e, _t) = ext_ed(
        "あいう かきく\n",
        r#"
(define-command! "mb-word" ""
  (lambda () (set-minibuffer-contents! (string-append (minibuffer-contents) (or (word-at-point) "")))))
(define-command! "mb-second" ""
  (lambda ()
    (minibuffer-select! 1)
    (message (string-append "選んだ: " (or (minibuffer-selected) "なし")))))
(define-command! "mb-done" "" (lambda () (minibuffer-exit!)))
(define-command! "mb-raw" "" (lambda () (minibuffer-exit-input!)))
(define-command! "mb-stop" "" (lambda () (minibuffer-quit!)))
(define-command! "pick3" ""
  (lambda () (completing-read "三つ: " '("あ" "い" "う") (lambda (s) (insert! s))
                              '(category . "three") '(require-match . #f))))
(define-command! "mb-where" ""
  (lambda ()
    (message (string-append (or (minibuffer-category) "-") " / " (or (minibuffer-prompt) "-")
                            " / " (number->string (length (or (minibuffer-candidates) '())))))))
(define-mode! "mb-mode" "" '(("M-i" "mb-word") ("C-c s" "mb-second") ("C-c d" "mb-done")
                             ("C-c r" "mb-raw") ("C-c q" "mb-stop") ("M-?" "mb-where")))
(define-mode! "mb-buffer-mode" "" '(("RET" "mb-stop")))
(set-minibuffer-keymap! #f "mb-mode")
(set-minibuffer-keymap! 'buffer "mb-buffer-mode")
(define hooks '())
(add-hook! 'minibuffer-setup (lambda (cat prompt) (set! hooks (cons (string-append "in:" cat) hooks))))
(add-hook! 'minibuffer-exit (lambda (cat r) (set! hooks (cons (string-append "out:" cat ":" (if r r "なし")) hooks))))
(define-command! "mb-hooks" ""
  (lambda () (message (apply string-append (map (lambda (h) (string-append h " ")) (reverse hooks))))))
"#,
    );
    // M-i: ポイントの所の単語を、入力に足す（組み込みのキーより先に引く）
    keys(&mut e, "M-x");
    typing(&mut e, 1, "s");
    keys(&mut e, "M-i");
    assert!(
        screen_trim(&mut e).iter().any(|r| r.contains("M-x") && r.contains("sあいう")),
        "{:?}",
        screen_trim(&mut e)
    );
    keys(&mut e, "C-g");
    // 打ちかけのキー（プレフィックス）と、ミニバッファの覗き見と、候補を選ぶこと
    mx(&mut e, "pick3");
    keys(&mut e, "M-?");
    assert_eq!(echo(&e), "three / 三つ:  / 3");
    keys(&mut e, "C-c");
    assert_eq!(echo(&e), "C-c-");
    keys(&mut e, "s");
    assert_eq!(echo(&e), "選んだ: い");
    keys(&mut e, "C-c d");
    assert_eq!(text(&e), "いあいう かきく\n");
    // M-RET と C-g に当たるもの
    mx(&mut e, "pick3");
    typing(&mut e, 1, "え");
    keys(&mut e, "C-c r");
    assert_eq!(text(&e), "いえあいう かきく\n");
    mx(&mut e, "pick3");
    keys(&mut e, "C-c q");
    assert_eq!(echo(&e), "Quit（ミニバッファ）");
    // カテゴリごとのキーは、全体のキーより先。RET も奪える（自己責任）
    keys(&mut e, "C-x b RET");
    assert_eq!(echo(&e), "Quit（ミニバッファ）");
    // 割り当てが無いキーの続きは、ミニバッファでは使えないと知らせる（組み込みのキーも動かさない）
    keys(&mut e, "M-x");
    keys(&mut e, "C-c z");
    assert_eq!(echo(&e), "C-c z はミニバッファでは使えない");
    keys(&mut e, "C-g");
    // フック（開いたとき、決めたとき、取りやめたとき）
    mx(&mut e, "mb-hooks");
    let want = "in:command out:command:なし in:command out:command:pick3 in:three out:three:い \
                in:command out:command:pick3 in:three out:three:え in:command out:command:pick3 \
                in:three out:three:なし in:buffer out:buffer:なし in:command out:command:なし in:command ";
    assert_eq!(echo(&e), want.split_whitespace().collect::<Vec<_>>().join(" ") + " ");
}

#[test]
fn 拡張のミニバッファのキーが_c_c_を使っても_場所を選ぶ_c_c_c_o_は効く() {
    let t = Tmp::new("xref-mini-ext");
    let (mut e, _sh) = lsp_opened(&t, NAV, true);
    e.resize(1, 80, 20);
    std::fs::write(
        t.path("init.scm"),
        r#"(define-command! "mb-f" "" (lambda () (message "mb-f")))
(define-mode! "mb-mode" "" '(("C-c C-f" "mb-f")))
(set-minibuffer-keymap! #f "mb-mode")"#,
    )
    .unwrap();
    e.ext_start_now(vec![t.path("init.scm")]);
    keys(&mut e, "C-n C-a M-f M-b M-?");
    assert!(lsp_wait(&mut e, |e| e.views[&1].mini.is_some()));
    // 拡張の C-c C-f は効く
    keys(&mut e, "C-c C-f");
    assert_eq!(echo(&e), "mb-f");
    // 拡張に無い C-c C-o は、組み込みの「*xref* バッファに出す」
    keys(&mut e, "C-c C-o");
    assert!(e.views[&1].mini.is_none(), "{}", echo(&e));
    assert_eq!(e.cur(1).name, "*xref*");
}

#[test]
fn ミニバッファのフックの中から_選んで決められる() {
    let (mut e, _t) = ext_ed(
        "",
        r#"
(add-hook! 'minibuffer-setup
  (lambda (cat prompt)
    (when (equal? cat "auto") (minibuffer-select! 1) (minibuffer-exit!))))
(define-command! "pick-auto" ""
  (lambda () (completing-read "選ぶ: " '("a" "b") (lambda (s) (insert! s)) '(category . "auto"))))
(define-command! "pick-manual" ""
  (lambda () (completing-read "選ぶ: " '("x" "y") (lambda (s) (insert! s)))))
"#,
    );
    mx(&mut e, "pick-auto");
    assert!(e.views[&1].mini.is_none(), "フックの中の minibuffer-exit! で閉じる");
    assert_eq!(text(&e), "b");
    // 頼んだことは、その場で片付けてある（次のミニバッファを閉じたりしない）
    mx(&mut e, "pick-manual");
    assert!(e.views[&1].mini.is_some());
    keys(&mut e, "RET");
    assert_eq!(text(&e), "bx");
}

#[test]
fn 同梱のミニバッファの拡張で_注記とキーが付く() {
    let (mut e, t) = ext_ed("あいう かきく\n", "");
    eval(&mut e, r#"(require "syake/minibuffer") (minibuffer-setup-keys!) (minibuffer-annotate-buffers!)"#);
    // M-i: ポイントの所の単語
    keys(&mut e, "M-< M-x");
    keys(&mut e, "M-i");
    assert!(screen_trim(&mut e).iter().any(|r| r.contains("M-x") && r.contains("あいう")), "{:?}", screen_trim(&mut e));
    keys(&mut e, "C-g");
    let f = t.path("mb.txt");
    std::fs::write(&f, "x").unwrap();
    e.find_file(1, &f, false);
    // C-x b の候補に、ファイルのパスを出す
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "mb.txt");
    let rows = screen_trim(&mut e);
    assert!(rows.iter().any(|r| r.contains("mb.txt") && r.contains(&t.0.display().to_string()[..6])), "{rows:?}");
    keys(&mut e, "C-g");
    // C-c C-f: いまのバッファのファイルの名前を、ミニバッファに入れる
    keys(&mut e, "M-x");
    keys(&mut e, "C-c C-f");
    let rows = screen_trim(&mut e);
    assert!(rows.iter().any(|r| r.contains("mb.txt")), "{rows:?}");
    keys(&mut e, "C-g");
}

#[test]
fn 拡張のミニバッファとタイマーとプロセス() {
    let (mut e, _t) = ext_ed(
        "",
        r#"
(define-command! "ask-name" ""
  (lambda () (read-string "名前: " (lambda (s) (insert! (string-append "こんにちは " s))))))
(define-command! "pick" ""
  (lambda () (completing-read "色: " '("赤" "青" "緑") (lambda (s) (insert! s)))))
(define-command! "confirm" ""
  (lambda () (y-or-n-p "消す？" (lambda (yes) (message (if yes "はい" "いいえ"))))))
(define-command! "later" ""
  (lambda () (run-at-time 0 (lambda () (insert! "[時間]")))))
"#,
    );
    mx(&mut e, "ask-name");
    typing(&mut e, 1, "鮭");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "こんにちは 鮭");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "", "コールバックの編集も 1 回の undo で戻る");
    mx(&mut e, "pick");
    typing(&mut e, 1, "青");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "青");
    mx(&mut e, "confirm");
    typing(&mut e, 1, "n");
    assert_eq!(echo(&e), "いいえ");
    mx(&mut e, "later");
    assert_eq!(text(&e), "青");
    let next = e.ext_tick(std::time::Instant::now());
    assert!(next.is_none());
    assert_eq!(text(&e), "青[時間]");
    // 取り消したタイマーは動かない
    eval(&mut e, "(cancel-timer! (run-at-time 0 (lambda () (insert! \"x\"))))");
    e.ext_tick(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(text(&e), "青[時間]");
    // プロセス（裏のスレッドで動かし、終わったらコールバック）
    #[cfg(unix)]
    let (argv, want) = (r#"'("sh" "-c" "echo 出力; exit 3")"#, "出力");
    // CI の cmd.exe のコードページ（437）では日本語を出せないので、ASCII にする
    #[cfg(windows)]
    let (argv, want) = (r#"'("cmd.exe" "/d" "/c" "echo out& exit 3")"#, "out");
    eval(
        &mut e,
        &format!(
            "(run-process {argv} (lambda (out code) (message (string-append (trim out) \" \" (number->string code)))))"
        ),
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !echo(&e).starts_with(want) {
        assert!(std::time::Instant::now() < until, "プロセスの結果が来ない: {}", echo(&e));
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.poll_ext();
    }
    assert_eq!(echo(&e), format!("{want} 3"));
    eval(&mut e, "(run-process '(\"no-such-program-x\") (lambda (o c) 1))");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !echo(&e).contains("を起動できない") {
        assert!(std::time::Instant::now() < until, "起動できないことが知らされない: {}", echo(&e));
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.poll_ext();
    }
}

/// 拡張のプロセスの知らせを、`cond` になるまで待つ
fn ext_wait_for(e: &mut Editor, what: &str, cond: impl Fn(&Editor) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cond(e) {
        assert!(std::time::Instant::now() < until, "{what}: {} / {}", text(e), echo(e));
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.poll_ext();
        e.ext_tick(std::time::Instant::now());
    }
}

#[test]
fn 拡張のプロセスの出力を少しずつ受け取り_止められる() {
    let (mut e, _t) = ext_ed("", "");
    // 少しずつ: 1 つ目の行が届いてから、2 つ目を出す
    #[cfg(unix)]
    let argv = r#"'("sh" "-c" "echo a; sleep 0.3; echo b; exit 2")"#;
    #[cfg(windows)]
    let argv = r#"'("cmd.exe" "/d" "/c" "echo a& ping -n 2 127.0.0.1 >nul& echo b& exit 2")"#;
    eval(
        &mut e,
        &format!(
            r#"(start-process {argv} (lambda (s) (insert! (string-append "[" (trim s) "]"))) (lambda (c) (insert! (string-append "=" (number->string c)))))"#
        ),
    );
    ext_wait_for(&mut e, "1 つ目の出力", |e| text(e).starts_with("[a]"));
    assert!(!text(&e).contains("[b]"), "終わる前に受け取る: {}", text(&e));
    ext_wait_for(&mut e, "終わり", |e| text(e).ends_with("=2"));
    assert!(text(&e).contains("[b]"), "{}", text(&e));
    // 止める: 終了コードの代わりに #f
    #[cfg(unix)]
    let long = r#"'("sleep" "30")"#;
    #[cfg(windows)]
    let long = r#"'("ping" "-n" "30" "127.0.0.1")"#;
    eval(
        &mut e,
        &format!(r#"(define p (start-process {long} (lambda (s) 1) (lambda (c) (insert! (if c "続いた" "止めた")))))"#),
    );
    assert_eq!(eval(&mut e, "(process-live? p)"), "#true");
    assert_eq!(eval(&mut e, "(kill-process! p)"), "#true");
    ext_wait_for(&mut e, "止まる", |e| text(e).ends_with("止めた"));
    assert_eq!(eval(&mut e, "(process-live? p)"), "#false");
    assert_eq!(eval(&mut e, "(kill-process! p)"), "#false");
}

#[test]
fn 拡張のウィンドウの_api() {
    let (mut e, _t) = ext_ed("main", "");
    e.resize(1, 80, 24);
    assert_eq!(eval(&mut e, "(length (window-list))"), "1");
    // 右に分けて、新しいウィンドウにバッファを出す（選ぶものは変えない）
    eval(
        &mut e,
        r#"(define w (split-window! (selected-window) 'right)) (set-window-buffer! w (get-buffer-create "*side*"))"#,
    );
    let side = e.buffer_by_name("*side*").unwrap();
    assert!(e.views[&1].shows(side));
    assert_eq!(e.cur(1).name, "t");
    assert_eq!(eval(&mut e, "(length (window-list))"), "2");
    assert_eq!(eval(&mut e, "(buffer-name (window-buffer w))"), "*side*");
    // 左右に分けたときの区切りの 1 桁は、どちらにも入らない
    assert_eq!(eval(&mut e, "(+ (window-width w) (window-width (selected-window)))"), "79");
    assert_eq!(eval(&mut e, "(equal? (get-buffer-window (get-buffer \"*side*\")) w)"), "#true");
    // ほかのウィンドウのポイント
    eval(&mut e, r#"(with-current-buffer (window-buffer w) (insert! "abcdef")) (set-window-point! w 3)"#);
    assert_eq!(eval(&mut e, "(window-point w)"), "3");
    // 選ぶと、いまのバッファも変わる
    assert_eq!(eval(&mut e, "(begin (select-window! w) (buffer-name (current-buffer)))"), "*side*");
    assert_eq!(e.cur(1).name, "*side*");
    eval(&mut e, "(delete-other-windows! (selected-window))");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
    assert_eq!(eval(&mut e, "(window-live? w)"), "#true");
    // display-buffer はほかのウィンドウに出す。消したウィンドウは使えない
    eval(&mut e, r#"(define d (display-buffer (get-buffer "t")))"#);
    assert_eq!(e.cur(1).name, "*side*");
    eval(&mut e, "(delete-window! d)");
    assert_eq!(eval(&mut e, "(window-live? d)"), "#false");
    assert!(eval(&mut e, "(window-buffer d)").contains("もう無い"));
    // pop-to-buffer! は出して選ぶ
    eval(&mut e, r#"(pop-to-buffer! (get-buffer "t"))"#);
    assert_eq!(e.cur(1).name, "t");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 2);
}

#[test]
fn 拡張のモードを言語につなぐ() {
    let t = Tmp::new("ext-lang-mode");
    std::fs::write(t.path("a.rs"), "fn main() {}\n").unwrap();
    std::fs::write(t.path("b.txt"), "x\n").unwrap();
    // 拡張を読む前に開いたバッファにも、読んだ後でつなぐ
    let mut e = ed("");
    e.find_file(1, &t.path("a.rs"), false);
    std::fs::write(
        t.path("init.scm"),
        r#"
(define-command! "rust-hello" "" (lambda () (insert! "hello")))
(define-mode! "my-rust-mode" "MyRust" '(("C-c C-h" "rust-hello")))
(set-language-mode! "rust" "my-rust-mode")
(add-mode-hook! "my-rust-mode" (lambda (b) (with-current-buffer b (goto-char! (point-max)) (insert! "// hook\n"))))
"#,
    )
    .unwrap();
    e.ext_start_now(vec![t.path("init.scm")]);
    e.ext_flush();
    assert_eq!(text(&e), "fn main() {}\n// hook\n", "読んだ後に、開いているバッファのフックを動かす");
    keys(&mut e, "M-< C-c C-h");
    assert!(text(&e).starts_with("hellofn main"), "言語のバッファにモードのキー: {}", text(&e));
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "my-rust-mode");
    assert_eq!(eval(&mut e, "(buffer-language (current-buffer))"), "rust");
    // 読み直しても、同じモードのフックは動かし直さない
    e.ext_reload();
    ext_wait(&mut e);
    e.ext_flush();
    assert_eq!(text(&e).matches("// hook").count(), 1);
    // ほかの言語のバッファには付けない
    e.find_file(1, &t.path("b.txt"), false);
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
    keys(&mut e, "C-c C-h");
    assert_eq!(text(&e), "x\n");
    assert!(eval(&mut e, r#"(set-language-mode! "cobol" "my-rust-mode")"#).contains("という言語は無い"));
}

const TODO_MODE: &str = r#"
(define-mode todo-mode "Todo"
  (doc "やることの一覧を扱う。")
  (files "*.todo" "TODO" "tasks/*.txt")
  (grammar markdown)
  (cmd todo-toggle ("C-c C-t" "C-c t") "印を付け外しする" (insert! "x") (message "toggle"))
  (cmd todo-sort #f "並べ替える" (message "sort"))
  (keys ("C-c C-n" next-line) ("C-c C-p" "previous-line"))
  (hook (lambda (b) (with-current-buffer b (goto-char! (point-max)) (insert! "hook\n")))))
"#;

#[test]
fn define_mode_でファイルの名前とキーとコマンドとフックを並べてモードを作る() {
    let (mut e, t) = ext_ed("", TODO_MODE);
    std::fs::create_dir_all(t.path("tasks/sub")).unwrap();
    for f in ["a.todo", "B.TODO", "TODO", "TODO.md", "a.todo.bak", "tasks/a.txt", "tasks/sub/a.txt"] {
        std::fs::write(t.path(f), "# a\n").unwrap();
    }
    let mut open = |f: &str| {
        e.find_file(1, &t.path(f), false);
        e.ext_flush();
        let mode = eval(&mut e, "(buffer-mode (current-buffer))");
        (mode, e.cur(1).lang.map(|l| l.name), text(&e))
    };
    // 拡張子（大文字と小文字は区別しない）、ファイルの名前、フォルダを含む形
    for f in ["a.todo", "B.TODO", "TODO", "tasks/a.txt"] {
        assert_eq!(open(f), ("todo-mode".into(), Some("markdown"), "# a\nhook\n".into()), "{f}");
    }
    // 合わないものには付けない
    assert_eq!(open("TODO.md"), ("#false".into(), Some("markdown"), "# a\n".into()));
    assert_eq!(open("a.todo.bak"), ("#false".into(), None, "# a\n".into()));
    assert_eq!(open("tasks/sub/a.txt"), ("#false".into(), None, "# a\n".into()));
    // 表示名は、色付けの言語の名前より先に出す
    e.find_file(1, &t.path("a.todo"), false);
    assert!(mode_line(&mut e).contains("(Todo)"), "{}", mode_line(&mut e));
    assert_eq!(eval(&mut e, "(buffer-mode-name (current-buffer))"), "Todo");
    // どちらのキーでも、M-x でも動く
    for k in ["C-c C-t", "C-c t"] {
        keys(&mut e, k);
        assert_eq!(echo(&e), "toggle");
    }
    mx(&mut e, "todo-sort");
    assert_eq!(echo(&e), "sort");
    // 名前を変えて保存すれば、モードも決め直す
    keys(&mut e, "C-x C-w C-a C-k");
    typing(&mut e, 1, &t.path("a.none").display().to_string());
    keys(&mut e, "RET");
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
    assert_eq!(e.cur(1).lang, None);
}

#[test]
fn define_mode_は開いているバッファにも効き_読み直して消せば外れる() {
    let t = Tmp::new("define-mode-reload");
    std::fs::write(t.path("a.todo"), "a\n").unwrap();
    let mut e = ed("");
    e.find_file(1, &t.path("a.todo"), false);
    assert_eq!(e.cur(1).lang, None);
    std::fs::write(t.path("init.scm"), TODO_MODE).unwrap();
    e.ext_start_now(vec![t.path("init.scm")]);
    e.ext_flush();
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("markdown"));
    assert_eq!(text(&e), "a\nhook\n");
    // 読み直しても、フックは動かし直さない
    e.ext_reload();
    ext_wait(&mut e);
    e.ext_flush();
    assert_eq!(text(&e), "a\nhook\n");
    std::fs::write(t.path("init.scm"), "(define x 1)").unwrap();
    ext_wait(&mut e);
    e.ext_flush();
    assert_eq!(e.cur(1).lang, None);
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
}

#[test]
fn define_mode_の優先順は_付けたもの_ファイルの名前_言語() {
    let scm = r#"
(define-mode a-mode "A" (language rust))
(define-mode b-mode "B" (files "*.x.rs"))
(define-mode c-mode "C" (files "b.x.rs"))
(define-mode d-mode "D" (grammar "python"))
"#;
    let (mut e, t) = ext_ed("", scm);
    let mut mode = |f: &str| {
        std::fs::write(t.path(f), "").unwrap();
        e.find_file(1, &t.path(f), false);
        eval(&mut e, "(buffer-mode (current-buffer))")
    };
    assert_eq!(mode("a.rs"), "a-mode");
    assert_eq!(mode("a.x.rs"), "b-mode");
    assert_eq!(mode("b.x.rs"), "c-mode", "いくつも合えば、後から作ったもの");
    // 付けたモードの grammar も当てはめ、外せば元の言語に戻す
    eval(&mut e, "(set-buffer-mode! (current-buffer) 'd-mode)");
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "d-mode");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("python"));
    eval(&mut e, "(set-buffer-mode! (current-buffer) #f)");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("rust"));
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "c-mode");
    // ファイルの無いバッファでも
    e.switch_to(1, 1);
    eval(&mut e, "(set-buffer-mode! (current-buffer) 'd-mode)");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("python"));
    eval(&mut e, "(set-buffer-mode! (current-buffer) #f)");
    assert_eq!(e.cur(1).lang, None);
    // 作り直して language を除けば、言語とのつなぎも外れる
    eval(&mut e, r#"(define-mode a-mode "A")"#);
    e.find_file(1, &t.path("a.rs"), false);
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
}

#[test]
fn define_mode_の書き間違いは_モードと項目の名前を添えて知らせる() {
    let (mut e, _t) = ext_ed("", "");
    let mut err = |clause: &str| eval(&mut e, &format!(r#"(define-mode x-mode "X" {clause})"#));
    let cases = [
        (
            r#"(colour "red")"#,
            "x-mode: colour という項目は無い（doc、files、language、grammar、keys、cmd、hook、parent、option）",
        ),
        ("oops", "x-mode: oops という項目は無い"),
        (r#"(cmd x-run "C-c x" "説明")"#, "x-mode: cmd の書き方が違う。(cmd 名前"),
        (r#"(cmd x-run "説明" (message "a") (message "b"))"#, "x-mode: cmd の書き方が違う"),
        (r#"(cmd next-line "C-c x" "説明" 1)"#, "x-mode: next-line は組み込みのコマンドの名前"),
        (r#"(keys "C-c x" "next-line")"#, "x-mode: keys の書き方が違う"),
        (r#"(keys ("C-c C-" "next-line"))"#, "x-mode: "),
        (r#"(keys ("C-c" "next-line") ("C-c x" "next-line"))"#, "x-mode: キー C-c x"),
        ("(language cobol)", "x-mode: cobol という言語は無い"),
        ("(files)", "x-mode: files の書き方が違う"),
        ("(doc)", "x-mode: doc の書き方が違う"),
        ("(hook 1)", "x-mode: hook の書き方が違う"),
        ("(cmd)", "x-mode: cmd の書き方が違う"),
    ];
    for (clause, want) in cases {
        let got = err(clause);
        assert!(got.contains(want), "{clause}: {got}");
    }
    // 項目の名前が変数と重なっている
    let got = eval(&mut e, r#"(let ([files 1]) (define-mode x-mode "X" (files "*.x")))"#);
    assert!(got.contains("x-mode: files という変数か関数がある"), "{got}");
    // 誤りがあれば、モードもコマンドも作らない
    eval(&mut e, r#"(define-mode x-mode "X" (cmd x-run "C-c x" "説明" 1) (colour))"#);
    assert_eq!(eval(&mut e, r#"(command-doc "x-run")"#), "#false");
    assert_eq!(eval(&mut e, "(mode-info 'x-mode 'label)"), "#false");
    // 無いコマンドを割り当てたら知らせる（1 度だけ）
    eval(&mut e, r#"(define-mode x-mode "X" (keys ("C-c x" "x-runn")))"#);
    e.ext_flush();
    assert_eq!(echo(&e), "x-mode の C-c x に割り当てた x-runn というコマンドは無い");
    eval(&mut e, r#"(define-mode y-mode "Y")"#);
    e.ext_flush();
    assert_eq!(echo(&e), "");
}

const MINOR_MODES: &str = r##"
(define-command! "major-x" "" (lambda () (message "major")))
(define-mode base-mode "Base" (files "*.txt") (keys ("C-c x" major-x) ("C-c y" major-x)))
(define-minor-mode a-mode "A"
  (doc "A の説明。
2 行目。")
  (cmd a-x "C-c x" "A の x" (message "a"))
  (hook (lambda (b) (set! log-text (string-append log-text "+a"))))
  (off-hook (lambda (b) (set! log-text (string-append log-text "-a")))))
(define-minor-mode b-mode "B" (cmd b-x "C-c x" "B の x" (message "b")))
(define-minor-mode rs-mode "Rs" (language rust) (files "*.md"))
(define-minor-mode g-mode "" (global #f) (cmd g-z "C-c z" "" (message "g")))
(define log-text "")
"##;

#[test]
fn define_minor_mode_でモードを重ねて付け外しする() {
    let (mut e, t) = ext_ed("", MINOR_MODES);
    std::fs::write(t.path("a.txt"), "").unwrap();
    e.find_file(1, &t.path("a.txt"), false);
    let press = |e: &mut Editor, k: &str| {
        keys(e, k);
        echo(e)
    };
    assert_eq!(press(&mut e, "C-c x"), "major");
    // 後から付けたもののキーが先。無いキーは、主なモードのもの
    mx(&mut e, "a-mode");
    assert_eq!(echo(&e), "a-mode を付けた");
    assert_eq!(press(&mut e, "C-c x"), "a");
    mx(&mut e, "b-mode");
    assert_eq!(press(&mut e, "C-c x"), "b");
    assert_eq!(press(&mut e, "C-c y"), "major");
    assert!(mode_line(&mut e).contains("(Base B A)"), "{}", mode_line(&mut e));
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "base-mode");
    assert_eq!(eval(&mut e, r#"(equal? (minor-modes (current-buffer)) '("b-mode" "a-mode"))"#), "#true");
    // もう一度で外す。C-u なら付いていても付けたまま（後から付けたことになる）
    mx(&mut e, "b-mode");
    assert_eq!(echo(&e), "b-mode を外した");
    assert_eq!(press(&mut e, "C-c x"), "a");
    keys(&mut e, "C-u");
    mx(&mut e, "a-mode");
    assert_eq!(echo(&e), "a-mode を付けた");
    // ほかのバッファには効かない
    e.switch_to(1, 1);
    assert_eq!(press(&mut e, "C-c x"), "C-c x は未定義");
    e.find_file(1, &t.path("a.txt"), false);
    // フックは、付いたときと外れたときに 1 度ずつ
    mx(&mut e, "a-mode");
    e.ext_flush();
    assert_eq!(eval(&mut e, "log-text"), "+a-a");
    // 読み直しても、付けたものは付いたまま
    mx(&mut e, "b-mode");
    e.ext_reload();
    ext_wait(&mut e);
    e.ext_flush();
    assert_eq!(press(&mut e, "C-c x"), "b");
}

#[test]
fn define_minor_mode_は言語とファイルの名前とすべてのバッファに付けられる() {
    let (mut e, t) = ext_ed("", MINOR_MODES);
    for f in ["a.rs", "a.md", "a.none"] {
        std::fs::write(t.path(f), "").unwrap();
    }
    let minors = |e: &mut Editor, f: &str| {
        e.find_file(1, &t.path(f), false);
        eval(e, r#"(let ([m (minor-modes (current-buffer))]) (if (null? m) "" (apply string-append m)))"#)
    };
    assert_eq!(minors(&mut e, "a.rs"), "rs-mode");
    assert_eq!(minors(&mut e, "a.md"), "rs-mode");
    assert_eq!(minors(&mut e, "a.none"), "");
    // 主なモードとしては付かない（言語の名前はそのまま）
    e.find_file(1, &t.path("a.rs"), false);
    assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "#false");
    assert!(mode_line(&mut e).contains("(Rust Rs"), "{}", mode_line(&mut e));
    // 自動で付いたものも、そのバッファだけ外せる
    mx(&mut e, "rs-mode");
    assert_eq!(echo(&e), "rs-mode を外した");
    assert_eq!(minors(&mut e, "a.rs"), "");
    assert_eq!(minors(&mut e, "a.md"), "rs-mode");
    // global: M-x で、すべてのバッファにまとめて付け外しする。表示名が空なら、モードラインに出さない
    mx(&mut e, "g-mode");
    assert_eq!(echo(&e), "g-mode をすべてのバッファに付けた");
    assert_eq!(minors(&mut e, "a.none"), "g-mode");
    assert!(!mode_line(&mut e).contains('('), "{}", mode_line(&mut e));
    keys(&mut e, "C-c z");
    assert_eq!(echo(&e), "g");
    eval(&mut e, "(set-minor-mode! (current-buffer) 'g-mode #f)");
    assert_eq!(minors(&mut e, "a.none"), "");
    assert_eq!(minors(&mut e, "a.rs"), "g-mode");
    eval(&mut e, "(set-global-minor-mode! 'g-mode #f)");
    assert_eq!(minors(&mut e, "a.rs"), "");
    // 取り違えは知らせる
    for (src, want) in [
        ("(set-buffer-mode! (current-buffer) 'a-mode)", "a-mode は重ねて付けるモードなので、set-minor-mode! で付ける"),
        ("(set-minor-mode! (current-buffer) 'base-mode #t)", "base-mode という重ねて付けるモードは無い"),
        ("(set-global-minor-mode! 'a-mode #t)", "a-mode は、(global …) を書いたモードではない"),
        (r#"(define-minor-mode q-mode "Q" (grammar rust))"#, "q-mode: grammar は define-minor-mode では使えない"),
        (r#"(define-mode q-mode "Q" (global #t))"#, "q-mode: global は define-mode では使えない"),
        (
            r#"(define-minor-mode q-mode "Q" (colour 1))"#,
            "（doc、files、language、keys、cmd、hook、global、off-hook、option）",
        ),
        (r#"(define-minor-mode next-line "Q")"#, "next-line: 組み込みのコマンドの名前"),
    ] {
        let got = eval(&mut e, src);
        assert!(got.contains(want), "{src}: {got}");
    }
}

#[test]
fn describe_mode_に重ねているモードも出す() {
    let (mut e, t) = ext_ed("", MINOR_MODES);
    e.resize(1, 100, 40);
    std::fs::write(t.path("a.txt"), "").unwrap();
    e.find_file(1, &t.path("a.txt"), false);
    mx(&mut e, "a-mode");
    keys(&mut e, "C-h m");
    let want = "Base（base-mode）
対象のファイル: *.txt

キー（base-mode）
  C-c y  major-x  \n
重ねているモード: A（a-mode）
A の説明。
2 行目。

キー（a-mode）
  C-c x  a-x  A の x
";
    assert!(text(&e).starts_with(want), "{}", text(&e));
}

#[test]
fn モードは_parent_のキーとフックと読み取り専用を引き継ぐ() {
    let scm = r##"
(define log-text "")
(define (note s) (lambda (b) (set! log-text (string-append log-text s))))
(define-mode base-mode "Base"
  (parent special-mode)
  (grammar markdown)
  (cmd base-x "x" "" (message "base x"))
  (cmd base-y "y" "" (message "base y"))
  (hook (note "base ")))
(define-mode child-mode "Child"
  (parent base-mode)
  (cmd child-x "x" "" (message "child x"))
  (hook (note "child ")))
"##;
    let (mut e, _t) = ext_ed("a\nb\nc\n", scm);
    e.resize(1, 100, 40);
    eval(&mut e, "(set-buffer-mode! (current-buffer) 'child-mode)");
    assert!(e.cur(1).read_only, "special-mode まで引き継ぐ");
    assert_eq!(e.cur(1).lang.map(|l| l.name), Some("markdown"));
    assert!(mode_line(&mut e).contains("(Child)"), "{}", mode_line(&mut e));
    keys(&mut e, "x");
    assert_eq!(echo(&e), "child x");
    keys(&mut e, "y");
    assert_eq!(echo(&e), "base y");
    keys(&mut e, "M-< n");
    assert_eq!(lc(&e), (1, 0));
    e.ext_flush();
    assert_eq!(eval(&mut e, "log-text"), "base child ", "引き継いだもののフックが先");
    keys(&mut e, "C-h m");
    let s = text(&e);
    assert!(s.contains("引き継いだモード: base-mode\n"), "{s}");
    assert!(s.contains("キー（base-mode）\n  y  base-y"), "隠れた x は出さない: {s}");
    assert!(s.contains("キー（special-mode）\n  q    quit-window"), "{s}");
    for (src, want) in [
        (r#"(define-mode z-mode "Z" (parent no-mode))"#, "z-mode: parent の no-mode というモードは無い"),
        (r#"(define-mode z-mode "Z" (parent z-mode))"#, "z-mode: parent の z-mode というモードは無い"),
        // 作り直して輪にしても、止まる
        (r#"(define-mode base-mode "Base" (parent child-mode))"#, ""),
    ] {
        let got = eval(&mut e, src);
        assert!(got.contains(want), "{src}: {got}");
    }
    keys(&mut e, "q x");
    assert_eq!(echo(&e), "child x");
}

#[test]
fn use_mode_で_あるモードを調整する() {
    let scm = r##"
(define-mode a-mode "A"
  (files "*.aa")
  (option mark "x" "印")
  (option width 10 "幅")
  (cmd a-x "x" "" (message (option-ref 'a-mode 'mark)))
  (cmd a-y "y" "" (message "y")))
;; 作った後でも、前でもよい
(use-mode a-mode (option mark "o") (keys ("z" a-x) ("y" #f)) (files "*.bb"))
(use-mode late-mode (option v 2) (cmd late-new "C-c n" "" (message "new")) (hook (lambda (b) (message "late"))))
(define-minor-mode late-mode "Late" (option v 1 "") (cmd late-v "C-c v" "" (message (number->string (option-ref 'late-mode 'v)))))
(use-mode late-mode (global #t))
"##;
    let (mut e, t) = ext_ed("", scm);
    e.ext_flush();
    for f in ["a.aa", "a.bb"] {
        std::fs::write(t.path(f), "").unwrap();
        e.find_file(1, &t.path(f), false);
        assert_eq!(eval(&mut e, "(buffer-mode (current-buffer))"), "a-mode");
        for k in ["x", "z"] {
            keys(&mut e, k);
            assert_eq!(echo(&e), "o");
        }
    }
    // #f は割り当てを外す（組み込みの、文字を入れる動きに戻る）
    keys(&mut e, "y");
    assert_eq!(text(&e), "y");
    keys(&mut e, "C-c v");
    assert_eq!(echo(&e), "2");
    keys(&mut e, "C-c n");
    assert_eq!(echo(&e), "new");
    eval(&mut e, "(option-set! 'a-mode 'mark \"q\")");
    keys(&mut e, "x");
    assert_eq!(echo(&e), "q");
    // 設定の値は describe-mode に出る
    e.resize(1, 100, 40);
    keys(&mut e, "C-h m");
    let s = text(&e);
    assert!(s.contains("\n設定\n  mark   \"q\"  印\n  width  10   幅\n"), "{s}");
    keys(&mut e, "q");
    for (src, want) in [
        ("(use-mode a-mode (option markk 1))", "use-mode a-mode: a-mode に markk という設定は無い（mark、width）"),
        ("(use-mode a-mode (doc \"x\"))", "use-mode a-mode: doc は use-mode では使えない"),
        ("(use-mode a-mode (global #t))", "use-mode a-mode: global は define-mode で作ったモードには使えない"),
        ("(use-mode late-mode (grammar rust))", "grammar は define-minor-mode で作ったモードには使えない"),
        ("(use-mode a-mode (option mark 1 \"説明\"))", "use-mode a-mode: option の書き方が違う"),
        ("(option-ref 'nothing 'x)", "nothing の設定は無い"),
    ] {
        let got = eval(&mut e, src);
        assert!(got.contains(want), "{src}: {got}");
    }
    // 無いモードは、読み終えてから知らせる
    eval(&mut e, "(use-mode a-modee (option mark 1))");
    e.ext_flush();
    assert_eq!(echo(&e), "use-mode の a-modee というモードは無い");
}

#[test]
fn use_mode_は同梱の拡張のモードを_読む前に調整できる() {
    let scm = r##"
(use-mode calendar-mode (keys ("t" calendar-goto-today)) (cmd cal-hi "z" "" (message "hi")))
(use-mode translate-mode (option provider "deepl") (option no-such 1))
(use-mode special-mode (keys ("j" next-line)))
(use-mode shell-mode (language rust))
"##;
    let (mut e, t) = ext_ed("", scm);
    e.resize(1, 80, 20);
    e.ext_flush();
    assert_eq!(echo(&e), "", "同梱のモードは、まだ読んでいなくても無いとは言わない");
    // 自動で付ける項目があれば読む。無ければ、呼ばれるまで読まない
    assert_eq!(eval(&mut e, "(mode-info 'shell-mode 'minor?)"), "#true");
    assert_eq!(eval(&mut e, "(mode-info 'calendar-mode 'label)"), "#false");
    std::fs::write(t.path("a.rs"), "").unwrap();
    e.find_file(1, &t.path("a.rs"), false);
    assert_eq!(eval(&mut e, "(car (minor-modes (current-buffer)))"), "shell-mode");
    mx(&mut e, "calendar");
    keys(&mut e, "C-f t");
    let today = echo(&e);
    keys(&mut e, "C-f .");
    assert_eq!(echo(&e), today);
    keys(&mut e, "z");
    assert_eq!(echo(&e), "hi");
    keys(&mut e, "q C-x C-b j");
    assert_eq!(lc(&e).0, 2, "special-mode のキーは、引き継いだモードにも効く");
    // 読んだときに誤りがあれば知らせる（モードはそのまま使える）
    mx(&mut e, "translate-status");
    e.ext_flush();
    let want = "use-mode translate-mode: translate-mode に no-such という設定は無い";
    let b = e.buffer_by_name("*Messages*").unwrap();
    assert!(e.bufs[&b].buf.text().contains(want), "{}", e.bufs[&b].buf.text());
}

/// 「モードの作り方」（docs/extend/modes.adoc）に載せた例を、そのまま拡張として動かす
#[test]
fn モードの作り方の文書の例が動く() {
    const DOC: &str = include_str!("../../../../docs/extend/modes.adoc");
    let blocks: Vec<&str> =
        DOC.split("[source,scheme]\n----\n").skip(1).map(|s| s.split("\n----\n").next().unwrap()).collect();
    let [memo, todo, init, review] = blocks.as_slice() else { panic!("例は 4 つ: {}", blocks.len()) };
    let t = Tmp::new("modes-doc");
    std::fs::create_dir_all(t.path("scheme")).unwrap();
    std::fs::write(t.path("scheme/todo.scm"), todo).unwrap();
    std::fs::write(t.path("init.scm"), format!("{memo}\n{init}\n{review}")).unwrap();
    let mut e = ed("");
    e.ext_start_now(vec![t.path("init.scm")]);
    e.resize(1, 100, 40);
    e.ext_flush();
    assert_eq!(echo(&e), "");
    let open = |e: &mut Editor, f: &str, s: &str| {
        std::fs::write(t.path(f), s).unwrap();
        e.find_file(1, &t.path(f), false);
        e.ext_flush();
    };

    open(&mut e, "a.memo", "");
    keys(&mut e, "C-c C-l");
    assert_eq!(text(&e), "----------\n");

    open(&mut e, "a.todo", "# 買い物\n[ ] 牛乳\n[ ] 卵\n");
    assert!(mode_line(&mut e).contains("(Todo:2)"), "{}", mode_line(&mut e));
    keys(&mut e, "C-c C-t");
    assert_eq!(echo(&e), "項目の行ではありません");
    keys(&mut e, "C-n C-c C-t");
    assert_eq!(text(&e), "# 買い物\n[✓] 牛乳\n[ ] 卵\n");
    assert!(mode_line(&mut e).contains("(Todo:1)"), "{}", mode_line(&mut e));
    keys(&mut e, "C-c d");
    assert_eq!(text(&e), "# 買い物\n[ ] 牛乳\n[ ] 卵\n");
    keys(&mut e, "C-c d C-n C-c C-a");
    typing(&mut e, 1, "パン");
    assert_eq!(text(&e), "# 買い物\n[✓] 牛乳\n[ ] 卵\n[ ] パン\n");
    keys(&mut e, "C-c C-l");
    assert_eq!(text(&e), "3: [ ] 卵\n4: [ ] パン\n");
    assert!(e.cur(1).read_only);
    keys(&mut e, "n RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("a.todo", (3, 0)));
    keys(&mut e, "C-c C-t C-c C-l");
    assert_eq!(text(&e), "3: [ ] 卵\n");
    keys(&mut e, "g");
    assert_eq!(text(&e), "3: [ ] 卵\n");
    keys(&mut e, "C-h m");
    assert!(text(&e).contains("引き継いだモード: special-mode"), "{}", text(&e));

    keys(&mut e, "C-x 1");
    e.find_file(1, &t.path("a.memo"), false);
    mx(&mut e, "review-mode");
    e.ext_flush();
    assert!(mode_line(&mut e).contains("(Memo Review)"), "{}", mode_line(&mut e));
    keys(&mut e, "M-< C-c C-r");
    assert!(text(&e).starts_with("TODO: ---"));
    assert!(e.cur(1).ext_faces.is_some());
    mx(&mut e, "review-mode");
    e.ext_flush();
    assert!(e.cur(1).ext_faces.is_none(), "外れたときに色も消す");
}

/// Steel のモジュールの中では、組み込みの関数の名前が書き換わる。項目の名前がそれと重ならないこと
#[test]
fn define_mode_はモジュールの中でも使える() {
    let (mut e, t) = ext_ed("", "");
    std::fs::write(
        t.path("m.scm"),
        format!(
            "(provide zz)\n(define zz 1)\n{TODO_MODE}(define-mode r-mode \"R\" (language rust))
(define-minor-mode m-mode \"M\" (global #t) (hook (lambda (b) b)) (off-hook (lambda (b) b)))
(define-mode o-mode \"O\" (parent todo-mode) (option o 1 \"\"))
(define (own-name) 1)
(define-options zz-group (a 1 \"\") (command 2 \"\") (own-name 3 \"\"))
(define-mode n-mode \"N\" (cmd own-name \"C-c o\" \"\" (message \"own\")))
(use-mode o-mode (option o 2))"
        ),
    )
    .unwrap();
    let path = t.path("m.scm").display().to_string().replace('\\', "/");
    assert_eq!(eval(&mut e, &format!("(require \"{path}\") zz")), "1");
    std::fs::write(t.path("a.todo"), "").unwrap();
    e.find_file(1, &t.path("a.todo"), false);
    e.ext_flush();
    assert_eq!(text(&e), "hook\n");
    keys(&mut e, "C-c t");
    assert_eq!(echo(&e), "toggle");
    assert_eq!(eval(&mut e, "(car (mode-info 'r-mode 'languages))"), "rust");
    assert_eq!(eval(&mut e, "(car (minor-modes (current-buffer)))"), "m-mode");
    assert_eq!(eval(&mut e, "(+ (option-ref 'o-mode 'o) (option-ref 'zz-group 'a))"), "3");
    // モジュールの関数や組み込みの関数と同じ名前でも、書いたとおりの名前になる
    assert_eq!(eval(&mut e, "(+ (option-ref 'zz-group 'command) (option-ref 'zz-group 'own-name))"), "5");
    mx(&mut e, "own-name");
    assert_eq!(echo(&e), "own");
}

#[test]
fn describe_mode_でモードの説明とキーを見せる() {
    let (mut e, t) = ext_ed("", TODO_MODE);
    e.resize(1, 100, 40);
    std::fs::write(t.path("a.todo"), "").unwrap();
    e.find_file(1, &t.path("a.todo"), false);
    keys(&mut e, "C-h m");
    assert_eq!(e.cur(1).name, "*Help*", "{}", echo(&e));
    let s = text(&e);
    let want = "Todo（todo-mode）
やることの一覧を扱う。
対象のファイル: *.todo、TODO、tasks/*.txt
このバッファの言語: markdown

キー（todo-mode）
  C-c C-t, C-c t  todo-toggle    印を付け外しする
  C-c C-n         next-line      ";
    assert!(s.starts_with(want.trim_end()), "{s}");
    assert!(s.contains("\nキーの無いコマンド\n  M-x  todo-sort  並べ替える\n"), "{s}");
    assert!(e.cur(1).read_only);
    // *Help* 自身の説明。q で閉じる
    keys(&mut e, "C-h m");
    assert!(text(&e).starts_with("Help（help-mode）\n説明を読むバッファ。\n"), "{}", text(&e));
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "a.todo");
    // カレンダー（同梱の見本）
    mx(&mut e, "calendar");
    keys(&mut e, "C-h m");
    let s = text(&e);
    assert!(s.starts_with("Calendar（calendar-mode）\n3 か月分のカレンダー"), "{s}");
    assert!(s.contains("\n  C-f, <right>  calendar-forward-day"), "{s}");
    assert!(s.contains("  g d "), "{s}");
    // define-mode を使っていないモード
    keys(&mut e, "q");
    std::fs::write(t.path("a.csv"), "a,b\n").unwrap();
    e.find_file(1, &t.path("a.csv"), false);
    keys(&mut e, "C-h m");
    let s = text(&e);
    assert!(s.starts_with("CSV\n") && s.contains("キー（csv-mode）\n"), "{s}");
    keys(&mut e, "q");
    std::fs::write(t.path("a.rs"), "").unwrap();
    e.find_file(1, &t.path("a.rs"), false);
    mx(&mut e, "describe-mode");
    let s = text(&e);
    assert!(s.starts_with("Rust\n") && s.contains("このモードだけのキーは無い。"), "{s}");
}

#[test]
fn 拡張のモードのキーは_組み込みのバッファのキーより先に引く() {
    let scm = r#"
(define-command! "my-send" "印を付けてから送る"
  (lambda () (insert! "!") (run-command "comint-send-input")))
(define-command! "my-echo" "知らせる" (lambda () (message "my-echo")))
(define-mode! "my-shell-mode" "MyShell" '(("RET" "my-send") ("C-c C-e" "my-echo")))
"#;
    let (mut e, _t) = ext_ed("", scm);
    e.resize(1, 40, 10);
    let b = e.comint_test_open(1, crate::comint::Session::detached(30, 6));
    comint_feed(&mut e, b, PROMPT);
    eval(&mut e, r#"(set-buffer-mode! (current-buffer) "my-shell-mode")"#);
    assert_eq!(echo(&e), "");
    // RET は拡張のモードのものが勝つ（組み込みの comint-send-input を奪える）
    typing(&mut e, 1, "echo hi");
    keys(&mut e, "RET");
    assert_eq!(comint_sent(&e, b), "echo hi!\r");
    // C-c は拡張のモードのプレフィックスだが、C-c C-c は拡張に無いので組み込みが効く
    keys(&mut e, "C-c C-e");
    assert_eq!(echo(&e), "my-echo");
    keys(&mut e, "C-c C-c");
    assert_eq!(comint_sent(&e, b), "\x03");
    // モードに無いキーは、組み込み（M-p は comint-previous-input）のまま
    keys(&mut e, "M-p");
    assert!(text(&e).ends_with("echo hi!"), "{}", text(&e));
    // モードラインのモードの名前も、拡張のモードのもの
    assert!(screen(&mut e).iter().any(|l| l.contains("(MyShell)")), "{:?}", screen(&mut e));
    // 外せば、組み込みのキーに戻る
    eval(&mut e, "(set-buffer-mode! (current-buffer) #f)");
    keys(&mut e, "C-c C-u RET");
    assert_eq!(comint_sent(&e, b), "\r");
}

#[test]
fn 拡張を読み直したら古いコールバックは動かさない() {
    let (mut e, t) =
        ext_ed("", r#"(define-command! "ask" "" (lambda () (read-string "?: " (lambda (s) (insert! s)))))"#);
    mx(&mut e, "ask");
    std::fs::write(t.path("init.scm"), "(define x 1)").unwrap();
    ext_wait(&mut e);
    typing(&mut e, 1, "abc");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "");
    assert_eq!(echo(&e), "拡張を読み直したので、取りやめた");
}

// ---------------------------------------------------------------------------
// 同梱の拡張: カレンダー（scheme/syake/calendar.scm）
// ---------------------------------------------------------------------------

/// カレンダーを 2026 年 12 月 20 日で出した状態（今日によらないように、日を決めて出す）
#[test]
fn バッファの一覧を出し_印を付けて消す() {
    let (mut e, t) = ext_ed("", "");
    e.resize(1, 100, 20);
    let f = t.path("a.txt");
    std::fs::write(&f, "hello\n").unwrap();
    e.find_file(1, &f, false);
    let a = e.views[&1].buf;
    let n = e.create_buffer("日本語の名前", Buffer::from_text("xyz"));
    e.switch_to(1, n);
    e.switch_to(1, a);
    keys(&mut e, "C-x C-b");
    assert_eq!(e.cur(1).name, "*Buffer List*", "{}", echo(&e));
    assert!(e.cur(1).read_only);
    // 作り直しても、差分は出さない
    keys(&mut e, "g C-x C-d");
    assert_eq!(e.cur(1).name, "*Buffer List*");
    assert_eq!(echo(&e), "*Buffer List* の差分は出さない（ファイルの無い、読み取り専用のバッファ）");
    let lines: Vec<String> = text(&e).lines().map(|l| l.trim_end().to_string()).collect();
    assert_eq!(lines[0], " CRM Buffer                 Size Mode             File");
    // 最近表示した順。いまのバッファに . 、日本語の名前の幅をそろえる
    assert!(lines[1].starts_with(" .   a.txt                     6 Fundamental      "), "{lines:?}");
    assert!(lines[1].ends_with("a.txt"), "{lines:?}");
    assert_eq!(lines[2], "     日本語の名前              3 Fundamental");
    assert!(lines.iter().any(|l| l.contains("*Messages*") && l.contains("  %  ")), "{lines:?}");
    assert_eq!(lc(&e), (1, 0), "いまのバッファの行");
    assert!(mode_line(&mut e).contains("(Buffer Menu)"), "{}", mode_line(&mut e));
    // d で消す印を付けて次の行へ、x で消す
    keys(&mut e, "n d");
    assert!(text(&e).lines().nth(2).unwrap().starts_with(" D"), "{}", text(&e));
    assert_eq!(lc(&e), (3, 0));
    keys(&mut e, "x");
    assert!(e.buffer_by_name("日本語の名前").is_none());
    assert!(!text(&e).contains("日本語の名前"));
    assert!(echo(&e).contains("消した 1"), "{}", echo(&e));
    // 未保存のファイルは消さない
    e.bufs.get_mut(&a).unwrap().buf.edit(0..0, "x");
    keys(&mut e, "g");
    assert!(text(&e).lines().nth(1).unwrap().starts_with(" . *"), "{}", text(&e));
    keys(&mut e, "M-< n d x");
    assert!(e.bufs.contains_key(&a));
    assert!(echo(&e).contains("未保存なので消さない"), "{}", echo(&e));
    // ~ で未保存の印を外す、% で読み取り専用
    keys(&mut e, "M-< n ~");
    assert!(!e.bufs[&a].buf.is_modified());
    keys(&mut e, "%");
    assert!(e.bufs[&a].read_only);
    keys(&mut e, "%");
    // RET でそのバッファへ。q で一覧を開く前のバッファへ
    keys(&mut e, "RET");
    assert_eq!(e.views[&1].buf, a);
    keys(&mut e, "C-x C-b q");
    assert_eq!(e.views[&1].buf, a);
    // C-u C-x C-b はファイルのバッファだけ
    keys(&mut e, "C-u C-x C-b");
    assert_eq!(text(&e).lines().count(), 2, "{}", text(&e));
    // o はほかのウィンドウに出して選ぶ
    keys(&mut e, "M-< n o");
    assert_eq!(e.views[&1].buf, a);
    assert_eq!(e.window_ids(1).len(), 2);
}

#[test]
fn 拡張から文字の幅_base64_xml_ファイル_http_を使う() {
    let (mut e, t) = ext_ed("", "");
    assert_eq!(eval(&mut e, r#"(string-width "日本語ab")"#), "8");
    assert_eq!(eval(&mut e, r#"(base64-encode "u:k")"#), "dTpr");
    assert_eq!(eval(&mut e, r#"(base64-encode "日本")"#), "5pel5pys");
    let v = eval(&mut e, r#"(xml-parse "<a xmlns='urn:x' xmlns:p='urn:p' k='v'><p:b>t&amp;u</p:b><c/></a>")"#);
    assert_eq!(v, r#"("a" (("k" "v")) ("b" () "t&u") ("c" ()))"#);
    assert_eq!(eval(&mut e, r#"(xml-parse "<a>")"#), "#false");
    // ファイルを読む（~ と、相対のパス）
    std::fs::write(t.path("r.json"), r#"{"a":"日本"}"#).unwrap();
    let p = t.path("r.json").display().to_string().replace('\\', "/");
    assert_eq!(eval(&mut e, &format!(r#"(read-file "{p}")"#)), r#"{"a":"日本"}"#);
    assert!(eval(&mut e, r#"(read-file "/no/such/file")"#).contains("/no/such/file"));
    let home = eval(&mut e, r#"(expand-file-name "~")"#);
    assert!(!home.ends_with('/') && home.len() > 1, "{home}");
    let x = std::path::Path::new(&home).join("x");
    assert_eq!(eval(&mut e, r#"(expand-file-name "~/x")"#), x.display().to_string());
    // キルリングへ
    eval(&mut e, r#"(kill-new "abc")"#);
    assert_eq!(e.kill_ring[0], "abc");
    keys(&mut e, "C-y");
    assert_eq!(text(&e), "abc");
    // 消えたバッファ
    assert_eq!(eval(&mut e, r#"(let ([b (get-buffer-create "z")]) (kill-buffer! b) (buffer-live? b))"#), "#false");
    assert_eq!(eval(&mut e, r#"(buffer-live? (current-buffer))"#), "#true");
    assert_eq!(eval(&mut e, r#"(equal? (current-buffer) (current-buffer))"#), "#true");
    // http でも https でもない URL は断る。つながらない先は (#f 理由) で知らせる
    assert!(eval(&mut e, r#"(http-request "GET" "ftp://x/" #f #f #f (lambda (s b) #t))"#).contains("http"));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    eval(
        &mut e,
        &format!(
            r#"(http-request "GET" "http://127.0.0.1:{port}/" #f #f 5 (lambda (s b) (message (if s "ok" (string-append "ng " b)))))"#
        ),
    );
    ext_wait_for(&mut e, "つながらない", |e| echo(e).starts_with("ng "));
}

#[test]
fn モードラインにプロジェクトの名前を出す() {
    let t = Tmp::new("project-name");
    let root = t.path("my-proj");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.txt"), "a\n").unwrap();
    let scm = t.path("init.scm");
    std::fs::write(&scm, "(set-mode-line! (lambda () (list \"[\" (mode-line-element 'project) \"]\")))").unwrap();
    let mut e = ed("");
    e.find_file(1, &root.join("src/a.txt"), false);
    let m = mode_line(&mut e);
    assert!(m.contains("  my-proj "), "{m}");
    // プロジェクトの外では出さない
    let lone = t.path("lone.txt");
    std::fs::write(&lone, "").unwrap();
    e.find_file(1, &lone, false);
    assert!(!mode_line(&mut e).contains("my-proj"));
    // 拡張のモードラインの要素
    e.ext_start_now(vec![scm]);
    e.find_file(1, &root.join("src/a.txt"), false);
    assert!(mode_line(&mut e).starts_with("[my-proj]"), "{}", mode_line(&mut e));
}

fn calendar_ed() -> (Editor, Tmp) {
    let (mut e, t) = ext_ed("", "");
    e.resize(1, 80, 20);
    mx(&mut e, "calendar");
    assert_eq!(e.cur(1).name, "*Calendar*", "{}", echo(&e));
    eval(&mut e, r#"(require "syake/calendar") (calendar-show (list 2026 12 20))"#);
    (e, t)
}

#[test]
fn カレンダーを出す() {
    let (mut e, _t) = calendar_ed();
    let t = text(&e);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(
        lines,
        [
            "      2026年11月              2026年12月              2027年1月",
            " 日 月 火 水 木 金 土    日 月 火 水 木 金 土    日 月 火 水 木 金 土",
            "  1  2  3  4  5  6  7           1  2  3  4  5                    1  2",
            "  8  9 10 11 12 13 14     6  7  8  9 10 11 12     3  4  5  6  7  8  9",
            " 15 16 17 18 19 20 21    13 14 15 16 17 18 19    10 11 12 13 14 15 16",
            " 22 23 24 25 26 27 28    20 21 22 23 24 25 26    17 18 19 20 21 22 23",
            " 29 30                   27 28 29 30 31          24 25 26 27 28 29 30",
            "                                                 31",
            "",
            " 2026年11月3日（火） 文化の日",
            " 2026年11月23日（月） 勤労感謝の日",
            " 2027年1月1日（金） 元日",
            " 2027年1月11日（月） 成人の日",
        ]
    );
    assert_eq!(echo(&e), "2026年12月20日（日）");
    // ポイントは 12 月 20 日の下の桁
    assert_eq!(lc(&e), (5, 26));
    assert!(mode_line(&mut e).contains("(Calendar)"), "{}", mode_line(&mut e));
    assert!(e.cur(1).read_only);
    // 日曜と祝日は赤（error の色）、土曜は青（attribute の色）
    let b = e.views[&1].buf;
    let fs = e.bufs[&b].ext_faces.as_ref().unwrap().visible(&e.bufs[&b].buf, 0..t.len());
    let face_of = |s: &str, nth: usize| {
        let p = t.match_indices(s).nth(nth).unwrap().0;
        fs.iter().rev().find(|(r, f, ..)| *f != 0 && r.contains(&p)).map(|x| x.1)
    };
    assert_eq!(face_of(" 3", 0), None, "11 月 3 日の前の空白には付けない");
    assert_eq!(face_of("23 24", 0), Some(face::DIAG_ERROR), "11 月 23 日は勤労感謝の日");
    assert_eq!(face_of("20 21 22", 0), Some(face::DIAG_ERROR), "12 月 20 日は日曜");
    assert_eq!(face_of("26    17", 0), Some(face::ATTRIBUTE), "12 月 26 日は土曜");
}

#[test]
fn カレンダーを動く() {
    let (mut e, _t) = calendar_ed();
    keys(&mut e, "C-f");
    assert_eq!(echo(&e), "2026年12月21日（月）");
    keys(&mut e, "C-u 3 C-b");
    assert_eq!(echo(&e), "2026年12月18日（金）");
    keys(&mut e, "C-n");
    assert_eq!(echo(&e), "2026年12月25日（金）");
    keys(&mut e, "C-a");
    assert_eq!(echo(&e), "2026年12月20日（日）");
    keys(&mut e, "C-e");
    assert_eq!(echo(&e), "2026年12月26日（土）");
    keys(&mut e, "M-a");
    assert_eq!(echo(&e), "2026年12月1日（火）");
    keys(&mut e, "M-e");
    assert_eq!(echo(&e), "2026年12月31日（木）");
    // 次の月は見えているので描き直さない。その先は、その月を真ん中にして描き直す
    keys(&mut e, "M-}");
    assert_eq!(echo(&e), "2027年1月31日（日）");
    assert!(text(&e).starts_with("      2026年11月"));
    keys(&mut e, "M-}");
    assert_eq!(echo(&e), "2027年2月28日（日）", "月の日数を超えれば月末");
    assert!(text(&e).starts_with("      2027年1月"), "{}", text(&e));
    keys(&mut e, "C-x ]");
    assert_eq!(echo(&e), "2028年2月28日（月）");
    keys(&mut e, "M-<");
    assert_eq!(echo(&e), "2028年1月1日（土） 元日");
    // 表示をずらす: 選んでいる日が見えなくなれば、真ん中の月の 1 日
    keys(&mut e, ">");
    assert_eq!(echo(&e), "2028年3月1日（水）");
    assert!(text(&e).starts_with("      2028年2月"));
    keys(&mut e, "<");
    assert_eq!(echo(&e), "2028年3月1日（水）", "見えている日はそのまま");
    keys(&mut e, "C-v");
    assert_eq!(echo(&e), "2028年5月1日（月）");
    assert!(text(&e).starts_with("      2028年4月"));
    // 日付を入れて移る
    keys(&mut e, "g d");
    typing(&mut e, 1, "2019/5/2");
    keys(&mut e, "RET");
    assert_eq!(echo(&e), "2019年5月2日（木） 国民の休日");
    keys(&mut e, "p d");
    assert_eq!(echo(&e), "2019年5月2日（木）は 1 年の 122 日目（残り 243 日）");
    keys(&mut e, "h");
    assert_eq!(echo(&e), "2019年5月2日（木） は 国民の休日");
    keys(&mut e, "g d");
    typing(&mut e, 1, "2019-2-30");
    keys(&mut e, "RET");
    assert_eq!(echo(&e), "2019-2-30 は日付ではない（2027-1-5 のように入れる）");
    // 書き込めない
    typing(&mut e, 1, "x");
    assert!(echo(&e).contains("読み取り専用"), "{}", echo(&e));
    // 閉じると、前のバッファに戻る
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "t");
    assert!(e.buffer_by_name("*Calendar*").is_none());
}

#[test]
fn カレンダーの祝日() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 200, 6);
    let year = |e: &mut Editor, y: i32| {
        eval(
            e,
            &format!(
                r#"(require "syake/calendar") (apply string-append (map (lambda (h) (string-append (number->string (cadr (car h))) "/" (number->string (list-ref (car h) 2)) (cadr h) " ")) (calendar-holidays {y} #f)))"#
            ),
        )
    };
    assert_eq!(
        year(&mut e, 2026),
        "1/1元日 1/12成人の日 2/11建国記念の日 2/23天皇誕生日 3/20春分の日 4/29昭和の日 5/3憲法記念日 5/4みどりの日 5/5こどもの日 5/6振替休日 7/20海の日 8/11山の日 9/21敬老の日 9/22国民の休日 9/23秋分の日 10/12スポーツの日 11/3文化の日 11/23勤労感謝の日 "
    );
    // 東京オリンピックの年
    assert_eq!(
        year(&mut e, 2020),
        "1/1元日 1/13成人の日 2/11建国記念の日 2/23天皇誕生日 2/24振替休日 3/20春分の日 4/29昭和の日 5/3憲法記念日 5/4みどりの日 5/5こどもの日 5/6振替休日 7/23海の日 7/24スポーツの日 8/10山の日 9/21敬老の日 9/22秋分の日 11/3文化の日 11/23勤労感謝の日 "
    );
    // 即位の年（前後が祝日に挟まれた日は国民の休日）
    assert!(year(&mut e, 2019).contains("4/29昭和の日 4/30国民の休日 5/1天皇の即位の日 5/2国民の休日 5/3憲法記念日"));
    assert_eq!(eval(&mut e, "(calendar-day-of-week 2000 1 1)"), "6");
    assert_eq!(eval(&mut e, "(calendar-days->date (calendar-date->days 2024 2 29))"), "(2024 2 29)");
    assert_eq!(eval(&mut e, "(calendar-holiday-name 2026 12 25)"), "#false");
}

#[test]
fn 同梱の拡張は設定のフォルダのファイルで差し替えられ_読み直しても使える() {
    let (mut e, t) = ext_ed("", "");
    e.resize(1, 80, 20);
    // 差し替えるファイル（設定のフォルダの scheme/ の下）
    let dir = t.path("scheme/syake");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("calendar.scm"),
        ";;;###autoload\n(define-command! \"calendar\" \"差し替えた\" (lambda () (message \"差し替えたカレンダー\")))\n(oops\n",
    )
    .unwrap();
    ext_wait(&mut e);
    mx(&mut e, "calendar");
    let msg = echo(&e);
    assert!(
        msg.starts_with("syake/calendar:") && msg.contains("Unexpected EOF"),
        "壊れていればモジュールの名前を出す: {msg}"
    );
    std::fs::write(
        dir.join("calendar.scm"),
        ";;;###autoload\n(define-command! \"calendar\" \"差し替えた\" (lambda () (message \"差し替えたカレンダー\")))\n",
    )
    .unwrap();
    ext_wait(&mut e);
    mx(&mut e, "calendar");
    assert_eq!(echo(&e), "差し替えたカレンダー");
    // 差し替えを消せば、同梱のものに戻る
    std::fs::remove_file(dir.join("calendar.scm")).unwrap();
    ext_wait(&mut e);
    mx(&mut e, "calendar");
    assert_eq!(e.cur(1).name, "*Calendar*");
    // init.scm を読み直しても（Engine を作り直しても）、読んだ同梱の拡張はまた読むので、キーが効く
    std::fs::write(t.path("init.scm"), "(define x 1)").unwrap();
    ext_wait(&mut e);
    keys(&mut e, "C-f");
    // 祝日なら、曜日の後ろに名前が付く
    assert!(echo(&e).contains('）'), "{}", echo(&e));
    assert!(mode_line(&mut e).contains("(Calendar)"));
}

// ---------------------------------------------------------------------------
// モードライン（set-mode-line!、define-face!、syake/mode-line）
// ---------------------------------------------------------------------------

/// モードラインの行（100 桁の端末で）のスパン
fn mode_line_spans(e: &mut Editor) -> Vec<syake_protocol::msg::Span> {
    e.resize(1, 100, 6);
    let (rows, _) = e.render(1).unwrap();
    rows[rows.len() - 2].clone()
}

fn spans_text(r: &[syake_protocol::msg::Span]) -> String {
    r.iter().map(|s| s.text.as_str()).collect()
}

const ML: &str = r##"
(define-face! 'ml-name "#ffffff" "#005f87" '(bold))
(set-mode-line!
  (lambda ()
    (list " " (list (mode-line-element 'buffer-name) 'ml-name)
          (if (mode-line-element 'read-only?) " %" #f)
          'fill
          (list "L" (mode-line-element 'line) " C" (mode-line-element 'column))
          (list " " '(face 9 #f underline)) "|")))
"##;

#[test]
fn モードラインは設定が無ければ組み込みのまま() {
    let (mut e, _t) = ext_ed("ab\ncd", "");
    let r = mode_line_spans(&mut e);
    assert_eq!(r.len(), 1);
    assert!(r[0].text.starts_with("-:---  t   All  L1 C0"), "{}", r[0].text);
    assert_eq!(r[0].attr, None);
}

#[test]
fn モードラインを関数で作る() {
    use super::render::{Metrics, width_of};
    use syake_protocol::msg::{Attr, Rgb, attr};
    let (mut e, _t) = ext_ed("ab\ncd", ML);
    let r = mode_line_spans(&mut e);
    let t = spans_text(&r);
    assert_eq!(width_of(&t, Metrics { tab: 8, cjk: false }), 100, "幅いっぱいに埋める: {t:?}");
    assert!(t.starts_with(" t "), "{t:?}");
    assert!(t.ends_with("L1 C0 |"), "{t:?}");
    let name = r.iter().find(|s| s.text == "t").unwrap_or_else(|| panic!("{r:?}"));
    assert_eq!(
        name.attr,
        Some(Attr { fg: Some(Rgb::Rgb(255, 255, 255)), bg: Some(Rgb::Rgb(0, 0x5f, 0x87)), flags: attr::BOLD })
    );
    assert_eq!(name.style, style::MODE_LINE, "下は組み込みのモードラインの色");
    let inline = r.iter().find(|s| s.attr.is_some_and(|a| a.flags == attr::UNDERLINE)).unwrap();
    assert_eq!(inline.attr.unwrap().fg, Some(Rgb::Index(9)));
    // 要素は、そのときの状態
    keys(&mut e, "C-n C-e");
    eval(&mut e, "(set-buffer-read-only! (current-buffer) #t)");
    let t = spans_text(&mode_line_spans(&mut e));
    assert!(t.starts_with(" t %"), "{t:?}");
    assert!(t.ends_with("L2 C2 |"), "{t:?}");
    // 選んでいないウィンドウは、暗いモードラインの上に作る
    keys(&mut e, "C-x 2");
    e.resize(1, 100, 12);
    let (rows, _) = e.render(1).unwrap();
    let other = rows.iter().find(|r| r.iter().any(|s| s.style == style::MODE_LINE_INACTIVE)).expect("暗いモードライン");
    assert!(spans_text(other).starts_with(" t %"));
}

#[test]
fn 端末の背景の明暗でテーマを選ぶ() {
    let mut e = ed("a");
    assert!(!e.background_ask(1), "auto でなければ尋ねない");
    e.views.get_mut(&1).unwrap().settings.color_theme = "auto".into();
    assert!(e.background_ask(1));
    assert!(!e.background_ask(1), "1 度だけ");
    assert!(e.background_pending(1), "答えが来るまで描かない");
    e.set_background(1, Some((0xfd, 0xf6, 0xe3)));
    assert!(!e.background_pending(1));
    assert_eq!(e.theme_name(1).as_deref(), Some("light"));
    let light = e.palette_update(1).unwrap();
    // 尋ね直している間は、前のまま
    e.background_recheck(1);
    assert!(e.background_ask(1) && !e.background_ask(1) && !e.background_pending(1));
    assert_eq!(e.theme_name(1).as_deref(), Some("light"));
    e.set_background(1, None);
    assert_eq!(e.theme_name(1).as_deref(), Some("dark"), "分からなければ、暗いとみなす");
    assert_ne!(e.palette_update(1).unwrap(), light);
    // M-x load-theme でも選べる
    let (mut e, _t) = ext_ed("a", "");
    eval(&mut e, "(load-theme! \"auto\")");
    assert!(e.background_ask(1), "{}", echo(&e));
}

#[test]
fn 拡張の色をテーマから取る() {
    use syake_protocol::msg::{Attr, Rgb, face};
    let (mut e, _t) = ext_ed("abc", "");
    eval(&mut e, "(define-face! 'mine 'keyword 'region '(bold))");
    eval(&mut e, "(set-mode-line! (lambda () (list (list \"x\" 'mine) (list \"y\" '(face mode_line.bg string)))))");
    let r = mode_line_spans(&mut e);
    let attr = |t: &str| r.iter().find(|s| s.text.trim() == t).and_then(|s| s.attr).unwrap_or_else(|| panic!("{r:?}"));
    let (fg, bg) = (Some(Rgb::Face(face::KEYWORD)), Some(Rgb::Bg(style::REGION)));
    assert_eq!(attr("x"), Attr { fg, bg, flags: syake_protocol::msg::attr::BOLD });
    assert_eq!((attr("y").fg, attr("y").bg), (Some(Rgb::Bg(style::MODE_LINE)), Some(Rgb::Face(face::STRING))));
    let mut p = crate::theme::load("nord", None).unwrap();
    p.derive();
    assert_eq!(p.resolve(fg.unwrap()), p.faces[face::KEYWORD as usize].fg);
    assert_eq!(p.resolve(bg.unwrap()), p.styles[style::REGION as usize].bg);
    assert!(p.styles[style::POINT as usize].fg.is_some());
    eval(&mut e, "(define-face! 'mine 'nothing #f '())");
    assert!(echo(&e).contains("は色ではない"), "{}", echo(&e));
}

#[test]
fn モードラインに関数の名前を出す() {
    let d = Tmp::new("which-function");
    std::fs::write(d.path("a.rs"), "impl A {\n    fn f() { }\n}\n").unwrap();
    let mut e = ed_rust();
    open(&mut e, &d.path("a.rs"));
    e.wait_syntax();
    keys(&mut e, "C-n C-e");
    assert!(!mode_line(&mut e).contains("[A::f]"), "既定では出さない");
    e.views.get_mut(&1).unwrap().settings.mode_line_function = true;
    assert!(mode_line(&mut e).contains("  [A::f]"), "{}", mode_line(&mut e));
    keys(&mut e, "M->");
    assert!(!mode_line(&mut e).contains("[A"), "{}", mode_line(&mut e));
}

#[test]
fn モードラインの部品を押すとコマンドを動かす() {
    use syake_protocol::msg::MouseKind::*;
    let (mut e, _t) = ext_ed("ab\ncd\n", "");
    // 押して離した後の、エコー領域
    let push = |e: &mut Editor, word: &str, y: u16| {
        let line = screen(e)[y as usize].clone();
        let x = line.find(word).unwrap_or_else(|| panic!("{word}: {line}")) as u16;
        click(e, Down, x, y);
        assert!(e.views[&1].mini.is_none(), "離すまでは動かさない");
        click(e, Up, x, y);
        // 候補が並ぶと、入力の行は上に動く
        let row = e.views[&1].win_area().h;
        let s = screen(e)[row].trim_end().to_string();
        e.keyboard_quit(1);
        e.views.get_mut(&1).unwrap().echo.clear();
        s
    };
    e.resize(1, 100, 12);
    assert!(push(&mut e, "L1 C0", 10).starts_with("Goto line"), "位置");
    let s = push(&mut e, "t   All", 10);
    assert!(s.contains("buffer"), "バッファの名前: {s}");
    assert_eq!(push(&mut e, "-----", 10), "", "何も無い所");
    // 引いたら、動かさない
    click(&mut e, Down, 8, 10);
    click(&mut e, Drag, 9, 10);
    click(&mut e, Up, 9, 10);
    assert!(e.views[&1].mini.is_none());
    // 上のウィンドウ（境目）でも。ほかのウィンドウなら、選ぶだけ
    keys(&mut e, "C-x 2");
    let top = screen(&mut e).iter().position(|l| l.starts_with("-:")).unwrap() as u16;
    assert!(top < 10 && push(&mut e, "L1 C0", top).starts_with("Goto line"));
    assert_eq!((push(&mut e, "L1 C0", 10), e.views[&1].wins.sel), (String::new(), 1));
    keys(&mut e, "C-x 1");
    // 関数で作ったもの、ヘッダーライン
    for code in [
        r##"(define-command! "hit" "x" (lambda () (message "hit")))"##,
        r##"(set-mode-line! (lambda () (list "あ" (list 'click "hit" "[A" (list 'click "goto-line" "B") "]") "z")))"##,
        r##"(set-header-line! (lambda () (list 'click "hit" "top")))"##,
    ] {
        eval(&mut e, code);
    }
    e.resize(1, 100, 12);
    let mut at = |x: u16, y: u16| {
        click(&mut e, Down, x, y);
        click(&mut e, Up, x, y);
        let s = screen(&mut e).last().unwrap().trim_end().to_string();
        e.keyboard_quit(1);
        e.views.get_mut(&1).unwrap().echo.clear();
        s
    };
    assert_eq!((at(1, 10), at(2, 10), at(5, 10), at(6, 10)), ("".into(), "hit".into(), "hit".into(), "".into()));
    assert!(at(4, 10).starts_with("Goto line"), "内側のコマンド");
    assert_eq!(at(1, 0), "hit", "ヘッダーライン");
}

#[test]
fn モードラインの関数のエラーは組み込みに戻す() {
    let (mut e, _t) = ext_ed("ab", "(set-mode-line! (lambda () (insert! \"x\") (list \"ok\")))");
    let t = spans_text(&mode_line_spans(&mut e));
    assert!(t.starts_with("-:---  t"), "組み込みのモードライン: {t:?}");
    assert_eq!(text(&e), "ab", "モードラインの関数の中では編集できない");
    assert!(echo(&e).starts_with("モードラインの関数のエラー"), "{}", echo(&e));
    assert!(echo(&e).contains("変えられない"), "{}", echo(&e));
    // 知らない色、知らない要素
    for (src, want) in [
        ("(set-mode-line! (lambda () (list (list \"a\" 'nope))))", "nope という色は無い"),
        ("(set-mode-line! (lambda () (list (mode-line-element 'nope))))", "nope という要素は無い"),
        ("(set-mode-line! (lambda () (list (list \"a\" '(face \"red\" #f)))))", "red は色ではない"),
        ("(set-mode-line! (lambda () (list (vector 1))))", "使えない"),
    ] {
        eval(&mut e, src);
        let t = spans_text(&mode_line_spans(&mut e));
        assert!(t.starts_with("-:---  t"), "{src}: {t:?}");
        assert!(echo(&e).contains(want), "{src}: {}", echo(&e));
    }
    // 関数の外では、要素は読めない。#f で組み込みに戻す
    assert!(eval(&mut e, "(mode-line-element 'line)").contains("モードラインの関数の中で使う"), "{}", echo(&e));
    eval(&mut e, "(set-mode-line! (lambda () (list \"mine\")))");
    assert!(spans_text(&mode_line_spans(&mut e)).starts_with("mine"));
    eval(&mut e, "(set-mode-line! #f)");
    assert!(spans_text(&mode_line_spans(&mut e)).starts_with("-:---  t"));
}

#[test]
fn モードラインは読み直しで設定に従う() {
    let (mut e, t) = ext_ed("ab", ML);
    assert!(spans_text(&mode_line_spans(&mut e)).starts_with(" t "));
    std::fs::write(t.path("init.scm"), "(define x 1)").unwrap();
    ext_wait(&mut e);
    assert!(spans_text(&mode_line_spans(&mut e)).starts_with("-:---  t"), "設定から消せば組み込みに戻る");
    std::fs::write(t.path("init.scm"), ML).unwrap();
    ext_wait(&mut e);
    assert!(spans_text(&mode_line_spans(&mut e)).starts_with(" t "));
}

#[test]
fn モードラインの見本の形() {
    use super::render::{Metrics, width_of};
    for (preset, want) in [("starship", "\u{E0B0}"), ("emoji", "📄")] {
        let (mut e, _t) = ext_ed("ab\ncd", &format!("(require \"syake/mode-line\") (mode-line-preset! '{preset})"));
        let t = spans_text(&mode_line_spans(&mut e));
        assert_eq!(echo(&e), "", "{preset}: {}", echo(&e));
        assert_eq!(width_of(&t, Metrics { tab: 8, cjk: false }), 100, "{preset}: {t:?}");
        assert!(t.contains(" t ") && t.contains(want) && t.contains("L1 C0 All"), "{preset}: {t:?}");
        eval(&mut e, "(set-buffer-read-only! (current-buffer) #t)");
        let t = spans_text(&mode_line_spans(&mut e));
        assert!(t.contains(if preset == "emoji" { "🔒" } else { "\u{F023}" }), "{preset}: {t:?}");
        eval(&mut e, "(mode-line-preset! 'default)");
        assert!(spans_text(&mode_line_spans(&mut e)).starts_with("-:%%-  t"));
    }
}

#[test]
fn モードラインに_git_のブランチと時刻を出す() {
    let t = repo("ml-branch", &[("a.txt", "a\nb\n")]);
    let mut e = ed_git(&t, "a.txt", "a\nb\n");
    assert!(mode_line(&mut e).contains("L1 C0  Git-main  "), "{}", mode_line(&mut e));
    typing(&mut e, 1, "x");
    settle(&mut e);
    assert!(mode_line(&mut e).contains("L1 C1  Git:main  "), "{}", mode_line(&mut e));
    let now = std::time::Instant::now();
    assert_eq!(e.clock_tick(now), None, "時刻を出さなければ、起きない");
    let conf = t.path("config.toml");
    std::fs::write(&conf, "[display]\nmode_line_branch = false\nmode_line_time = \"<%Y%%>\"\n").unwrap();
    e.set_config_paths(vec![conf.clone()]);
    e.check_config();
    let s = mode_line(&mut e);
    assert!(!s.contains("main") && s.contains("  <20") && s.contains("%> --"), "{s}");
    let left = e.clock_tick(now).unwrap() - now;
    assert!(left <= std::time::Duration::from_millis(60_005), "{left:?}");
    std::fs::write(&conf, "[display]\nmode_line_time = \"%-S\"\n").unwrap();
    e.check_config();
    assert!(e.clock_tick(now).unwrap() - now <= std::time::Duration::from_millis(1_005), "秒を出すなら、毎秒");
    // 書式の誤りは、設定のエラー
    std::fs::write(&conf, "[display]\nmode_line_time = \"%H:%\"\n").unwrap();
    e.check_config();
    assert!(echo(&e).contains("時刻の書式ではない"), "{}", echo(&e));
}

#[test]
fn モードラインの関数は変わったときだけ呼ぶ() {
    let scm = "(define n (box 0))
(set-mode-line! (lambda () (set-box! n (+ 1 (unbox n))) (list \"n=\" (unbox n) \" \" (mode-line-element 'line))))";
    let (mut e, _t) = ext_ed("ab\ncd\nef", scm);
    let at = |e: &mut Editor| spans_text(&mode_line_spans(e)).trim_end().to_string();
    assert_eq!(at(&mut e), "n=1 1");
    assert_eq!(at(&mut e), "n=1 1", "何も変わらなければ呼ばない");
    keys(&mut e, "C-n");
    assert_eq!(at(&mut e), "n=2 2");
    typing(&mut e, 1, "x");
    assert_eq!(at(&mut e), "n=3 2");
    // ほかのウィンドウを加えても、変わったものだけ
    keys(&mut e, "C-x 3");
    let n = |e: &mut Editor| {
        at(e);
        eval(e, "(unbox n)").parse::<usize>().unwrap()
    };
    let a = n(&mut e);
    // 拡張の処理が動けば、呼び直す（2 つのウィンドウで 1 回ずつ）
    assert_eq!(n(&mut e), a + 2);
    eval(&mut e, "(force-mode-line-update!)");
    assert_eq!(n(&mut e), a + 4);
}

#[test]
fn ヘッダーラインを出す() {
    let scm = "(set-header-line! (lambda () (and (equal? (mode-line-element 'buffer-name) \"t\")
        (list \"H\" (mode-line-element 'line) 'fill \"R\"))))";
    let text = (1..=20).map(|i| format!("{i}\n")).collect::<String>();
    let (mut e, _t) = ext_ed(&text, scm);
    e.resize(1, 40, 10);
    let rows = |e: &mut Editor| {
        e.render(1).unwrap().0.iter().map(|r| spans_text(r).trim_end().to_string()).collect::<Vec<_>>()
    };
    let r = rows(&mut e);
    assert_eq!((r[0].as_str(), r[1].as_str(), r[7].as_str()), (&*format!("H1{}R", " ".repeat(37)), "1", "7"));
    assert!(r[8].starts_with("-:"), "{r:?}");
    assert_eq!(e.render(1).unwrap().1, (0, 1), "本文は 1 行下から");
    // ページの送りは、本文の行の数で
    keys(&mut e, "C-v");
    assert_eq!(rows(&mut e)[1], "6");
    // 低いウィンドウと、関数が何も返さないバッファでは出さない
    e.resize(1, 40, 5);
    assert!(!rows(&mut e)[0].starts_with('H'));
    e.resize(1, 40, 10);
    eval(&mut e, "(switch-to-buffer! (get-buffer-create \"other\"))");
    assert_eq!(rows(&mut e)[0], "");
    // バッファごとのもの（部品のリスト）が先
    eval(&mut e, "(set-buffer-header-line! (current-buffer) (list \"Name\" 'fill \"Size\"))");
    assert_eq!(rows(&mut e)[0], format!("Name{}Size", " ".repeat(32)));
    eval(&mut e, "(set-buffer-header-line! (current-buffer) #f)");
    assert_eq!(rows(&mut e)[0], "");
    // 誤りは知らせて外す
    eval(&mut e, "(set-header-line! (lambda () (car '())))");
    rows(&mut e);
    assert!(echo(&e).starts_with("ヘッダーラインのエラー"), "{}", echo(&e));
    e.views.get_mut(&1).unwrap().echo.clear();
    rows(&mut e);
    assert_eq!(echo(&e), "");
}

#[test]
fn ヘッダーラインの見本はファイルの場所を出す() {
    let (mut e, _t) = ext_ed("", "(require \"syake/mode-line\") (header-line-preset! 'path)");
    let t = repo("header", &[("a.txt", "a\n")]);
    std::fs::create_dir_all(t.path("repo/src")).unwrap();
    std::fs::write(t.path("repo/src/b.txt"), "b\n").unwrap();
    open(&mut e, &t.path("repo/src/b.txt"));
    e.resize(1, 60, 10);
    let r = spans_text(&e.render(1).unwrap().0[0]);
    assert_eq!(r.trim_end(), " repo › src › b.txt", "{}", echo(&e));
    // 新しいファイルと、ファイルでないバッファ
    open(&mut e, &t.path("repo/new.txt"));
    assert_eq!(spans_text(&e.render(1).unwrap().0[0]).trim_end(), " repo › new.txt");
    mx(&mut e, "customize");
    assert_eq!(e.cur(1).name, "*Customize*");
    assert!(!spans_text(&e.render(1).unwrap().0[0]).contains('›'));
}

// ---------------------------------------------------------------------------
// Markdown のプレビュー（M-x markdown-preview）
// ---------------------------------------------------------------------------

/// Markdown のバッファ "t"（80 桁 × 20 行）
fn ed_md(text: &str) -> Editor {
    let mut e = ed(text);
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.md"));
    e.resize(1, 80, 20);
    e
}

/// "t" のプレビューのバッファと、それを出しているウィンドウ
fn preview_win(e: &Editor) -> (u32, usize) {
    let t = e.buffer_by_name("t").unwrap();
    let p = e.preview_of(t).expect("プレビューがある");
    (p, e.views[&1].other_window_showing(p).expect("ほかのウィンドウに出している"))
}

fn preview_text(e: &Editor) -> String {
    e.bufs[&preview_win(e).0].buf.text()
}

fn preview_top(e: &mut Editor) -> usize {
    let (_, w) = preview_win(e);
    e.in_window(1, w, |ed, id| ed.views[&id].top.line)
}

#[test]
fn 置き場の文字が使える端末ではプレビューの_mermaid_を画像にする() {
    use syake_protocol::msg::ImageCaps;
    let mut e = ed_md("前\n\n```mermaid\nflowchart TD\n  A[エディタ] --> B[保存]\n```\n\n後\n");
    e.views.get_mut(&1).unwrap().term.image = ImageCaps { placeholder: true, direct: false, cell: (8, 16) };
    mx(&mut e, "markdown-preview");
    let text = preview_text(&e);
    assert!(!text.contains('┌') && text.starts_with("  前\n\n    \n") && text.ends_with("\n\n  後\n"), "{text}");
    // 描画の前に画像を送り、描画の行に置き場の文字を置く（ID は 1）
    let f = e.frame(1).expect("描く");
    let msgs = e.take_image_msgs(1);
    let [ImageMsg::Data { id: 1, png, cols, rows, direct: false }] = msgs.as_slice() else { panic!("{msgs:?}") };
    assert!(png.starts_with(b"\x89PNG") && *cols > 0 && *rows > 0);
    let spans: Vec<&syake_protocol::msg::Span> =
        f.rows.iter().flat_map(|(_, r)| r.iter()).filter(|s| s.style == style::IMAGE).collect();
    assert_eq!(spans.len(), usize::from(*rows), "画像の行ごとに 1 つ");
    assert!(spans.iter().all(|s| s.face == 1));
    assert!(spans[0].text.starts_with("\u{10EEEE}\u{0305}\u{0305}"), "{:?}", spans[0].text);
    // 描き直しても、同じ画像は送り直さない
    keys(&mut e, "M->");
    typing(&mut e, 1, "x");
    e.preview_tick(std::time::Instant::now() + std::time::Duration::from_secs(1));
    e.frame(1);
    assert!(e.take_image_msgs(1).is_empty());
    // 設定で切れば、文字の図に戻す
    e.global.markdown_preview_images = "none".into();
    e.preview_tick(std::time::Instant::now());
    assert!(preview_text(&e).contains("│ エディタ │"), "{}", preview_text(&e));
    let f = e.frame(1).expect("描く");
    assert!(f.rows.iter().flat_map(|(_, r)| r.iter()).all(|s| s.style != style::IMAGE));
}

#[test]
fn その場に置ける端末ではプレビューの画像をその場に置く() {
    use syake_protocol::msg::ImageCaps;
    let mut e = ed_md("```mermaid\nflowchart TD\n  A --> B\n```\n");
    e.views.get_mut(&1).unwrap().term.image = ImageCaps { placeholder: false, direct: true, cell: (8, 16) };
    mx(&mut e, "markdown-preview");
    let f = e.frame(1).expect("描く");
    let msgs = e.take_image_msgs(1);
    let [ImageMsg::Data { id: 1, png, rows, direct: true, .. }] = msgs.as_slice() else { panic!("{msgs:?}") };
    let spans: Vec<_> = f.rows.iter().flat_map(|(_, r)| r.iter()).filter(|s| s.face == 1).collect();
    assert_eq!(spans.len(), usize::from(*rows));
    assert!(spans.iter().all(|s| s.style == style::IMAGE_DIRECT));
    // 画像の高さは行の画素（2 倍の細かさで 32）の整数倍
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    assert_eq!(h, u32::from(*rows) * 32);
    // 置き場の文字に切り替えれば、消して送り直す
    e.global.markdown_preview_images = "placeholder".into();
    e.frame(1);
    let msgs = e.take_image_msgs(1);
    assert!(matches!(msgs.as_slice(), [ImageMsg::Delete(1), ImageMsg::Data { id: 2, direct: false, .. }]), "{msgs:?}");
}

/// 表の中の画像は、1 行にいくつも並ぶ。それぞれの桁に置き、間の罫線は残す
#[test]
fn プレビューの表の中の画像を桁に合わせて置く() {
    use syake_protocol::msg::ImageCaps;
    for direct in [false, true] {
        let t = Tmp::new("preview-cell-image");
        let svg =
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="32"><rect width="80" height="32"/></svg>"#;
        std::fs::write(t.0.join("a.svg"), svg).unwrap();
        let (mut e, _) = opened(&t, "t.md", "|A|B|\n|-|-|\n|![](a.svg)|![](a.svg)|\n");
        e.resize(1, 100, 20);
        e.views.get_mut(&1).unwrap().term.image = ImageCaps { placeholder: !direct, direct, cell: (8, 16) };
        mx(&mut e, "markdown-preview");
        let f = e.frame(1).expect("描く");
        assert_eq!(e.take_image_msgs(1).len(), 1, "同じ画像は 1 度だけ送る");
        let st = if direct { style::IMAGE_DIRECT } else { style::IMAGE };
        let rows: Vec<_> = f.rows.iter().filter(|(_, r)| r.iter().any(|s| s.style == st)).collect();
        assert_eq!(rows.len(), 2);
        for (n, (_, r)) in rows.iter().enumerate() {
            let cells: Vec<_> = r.iter().filter(|s| s.style == st).map(|s| s.text.clone()).collect();
            assert_eq!(cells, vec![syake_protocol::image::placeholder_cells(n, 0, 10); 2]);
            // 置き場の文字は 1 桁ずつ
            let line: String = r.iter().map(|s| if s.style == st { "#".repeat(10) } else { s.text.clone() }).collect();
            let table = &line[line.find('│').expect("表")..];
            assert!(table.starts_with("│ ##########") && table.matches("│ ##########").count() == 2, "{line}");
            assert!(table.trim_end().ends_with('│'), "{line}");
        }
    }
}

#[test]
fn 置き場の文字が使えない端末では画像にしない() {
    let mut e = ed_md("```mermaid\nflowchart TD\n  A --> B\n```\n");
    mx(&mut e, "markdown-preview");
    assert!(preview_text(&e).contains('┌'), "{}", preview_text(&e));
    e.frame(1);
    assert!(e.take_image_msgs(1).is_empty());
}

#[test]
fn markdown_preview_は隣に出し_編集が止まってから描き直す() {
    let mut e = ed_md("# Title\n\nhello\n");
    mx(&mut e, "markdown-preview");
    assert!(matches!(e.views[&1].wins.layout, super::window::Layout::Split { side: true, .. }), "既定は右に分ける");
    assert_eq!(e.cur(1).name, "t", "選ぶのは元のウィンドウのまま");
    assert_eq!(preview_text(&e), "  Title\n  ═════\n\n  hello\n");
    let (p, _) = preview_win(&e);
    assert_eq!(e.bufs[&p].name, "*Preview: t*");
    assert!(e.bufs[&p].read_only);
    // 打ったすぐ後は描き直さず、止まってから遅れの分だけ待つ
    keys(&mut e, "M-> C-b");
    typing(&mut e, 1, " world");
    let now = std::time::Instant::now();
    assert!(e.preview_tick(now).is_some_and(|t| t > now));
    assert_eq!(preview_text(&e), "  Title\n  ═════\n\n  hello\n");
    assert_eq!(preview_top(&mut e), 0, "描き直す前は追従しない（位置がずれているので）");
    e.preview_tick(now + std::time::Duration::from_millis(400));
    assert_eq!(preview_text(&e), "  Title\n  ═════\n\n  hello world\n");
    // 分け方を切り替える（左右 ⇔ 上下）。幅が変わるので描き直す
    mx(&mut e, "markdown-preview-toggle-split");
    assert_eq!(echo(&e), "プレビューを上下に分けた");
    assert!(matches!(e.views[&1].wins.layout, super::window::Layout::Split { side: false, .. }));
    mx(&mut e, "markdown-preview-toggle-split");
    assert_eq!(echo(&e), "プレビューを左右に分けた");
    assert!(matches!(e.views[&1].wins.layout, super::window::Layout::Split { side: true, .. }));
    // もう一度 M-x markdown-preview しても、ウィンドウは増やさない
    mx(&mut e, "markdown-preview");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 2);
    // プレビューの q でウィンドウごと閉じる
    keys(&mut e, "C-x o q");
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
    assert_eq!(e.cur(1).name, "t");
}

/// `name` を開き、プレビューを出して、プレビューのウィンドウを選んだ状態（URL は開かずに記録する）
fn link_ed(t: &Tmp, name: &str, text: &str) -> Editor {
    let (mut e, _) = opened(t, name, text);
    e.resize(1, 60, 24);
    e.ext_start_now(vec![]);
    mx(&mut e, "preview");
    let p = e.preview_of(e.views[&1].buf).unwrap();
    let w = e.views[&1].other_window_showing(p).unwrap();
    e.select_window(1, w);
    eval(&mut e, r#"(set-browse-url-function! (lambda (url) (message (string-append "OPEN " url))))"#);
    e
}

#[test]
fn 脚注を行き来する() {
    let t = Tmp::new("footnote-link");
    let md = "# 題\n\n本文[^a]と[^b]。\n\n次の段落。\n\n[^a]: あの注\n[^b]: びの注\n";
    let mut e = link_ed(&t, "a.md", md);
    let here = |e: &Editor| {
        let (b, p) = (e.buf(1), e.point(1));
        b.slice(p..b.line_end(b.line_of(p))).to_string()
    };
    keys(&mut e, "M-< TAB TAB RET");
    assert_eq!(here(&e), "[b] びの注");
    keys(&mut e, "RET");
    assert_eq!(here(&e), "[b]。", "本文の印から戻る");
    // 元の文書でも
    keys(&mut e, "C-x o M-< C-s [ ^ a RET C-c C-o");
    assert_eq!(here(&e), "[^a]: あの注");
    keys(&mut e, "C-c C-o");
    assert_eq!(here(&e), "[^a]と[^b]。");
}

#[test]
fn プレビューのリンクを端末に伝える() {
    let t = Tmp::new("osc8");
    let md = "[名前](https://a.b/日) [中](b.md) [節](#x) [悪](javascript:x) <mailto:a@b.c>\n";
    let mut e = link_ed(&t, "a.md", md);
    let links = |e: &mut Editor| -> Vec<(String, String)> {
        let spans = e.render(1).unwrap().0.into_iter().flatten();
        spans.filter_map(|s| Some((s.text, s.link?))).collect()
    };
    let want = [("名前", "https://a.b/%E6%97%A5"), ("mailto:a@b.c", "mailto:a@b.c")];
    e.views.get_mut(&1).unwrap().last = None;
    assert_eq!(links(&mut e), want.map(|(a, b)| (a.to_string(), b.to_string())));
    let v = e.views.get_mut(&1).unwrap();
    (v.settings.hyperlinks, v.last) = (false, None);
    assert_eq!(links(&mut e), []);
}

#[test]
fn 画面の中で設定を変える() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 100, 200);
    let t = Tmp::new("customize");
    let conf = t.path("config.toml");
    std::fs::write(&conf, "# 頭\n[editor]\ntab_width = 4 # 幅\n\n[mode.rust.editor]\ntab_width = 3\n").unwrap();
    e.set_config_paths(vec![conf.clone()]);
    let file = || std::fs::read_to_string(&conf).unwrap();
    mx(&mut e, "customize");
    assert_eq!(e.cur(1).name, "*Customize*");
    let here = |e: &Editor| {
        let (b, p) = (e.buf(1), e.point(1));
        b.slice(p..b.line_end(b.line_of(p))).to_string()
    };
    assert!(here(&e).starts_with("▸ tab_width "), "{} / {}", echo(&e), text(&e));
    assert!(here(&e).ends_with(" 4                         config.toml:3"), "{}", here(&e));
    // 打って変える（後ろのコメントは残る）
    keys(&mut e, "RET C-a C-k 2 RET");
    assert_eq!(file(), "# 頭\n[editor]\ntab_width = 2 # 幅\n\n[mode.rust.editor]\ntab_width = 3\n");
    assert_eq!((e.views[&1].settings.tab_width, echo(&e).as_str()), (2, "editor.tab_width は 2 になった"));
    assert!(here(&e).contains(" 2 "), "{}", here(&e));
    // 使えない値
    keys(&mut e, "RET C-a C-k 9 9 RET");
    assert!(echo(&e).starts_with("editor.tab_width: "), "{}", echo(&e));
    assert!(file().contains("tab_width = 2 # 幅"));
    // on と off
    keys(&mut e, "n n RET");
    assert!(
        e.views[&1].settings.indent_tabs && file().contains("tab_width = 2 # 幅\nindent_tabs = true\n"),
        "{}",
        file()
    );
    // 説明
    keys(&mut e, "TAB");
    assert!(text(&e).contains("\n    既定は false\n"), "{}", text(&e));
    assert!(text(&e).contains("\n読むファイル: "), "{}", text(&e));
    keys(&mut e, "TAB d");
    assert_eq!(echo(&e), "editor.indent_tabs は false になった");
    assert!(!e.views[&1].settings.indent_tabs && !file().contains("indent_tabs"));
    // 絞り込みと、決まった値
    keys(&mut e, "/");
    typing(&mut e, 1, "display.language\n");
    keys(&mut e, "RET");
    typing(&mut e, 1, "ja\n");
    assert!(file().ends_with("\n[display]\nlanguage = \"ja\"\n"), "{}", file());
    keys(&mut e, "/ C-a C-k RET");
    typing(&mut e, 1, "/truncate_lines\n");
    keys(&mut e, "RET");
    typing(&mut e, 1, "true\n");
    assert_eq!(e.views[&1].settings.truncate_lines, crate::config::Truncate::Always);
    // 配列は TOML の書き方で
    keys(&mut e, "/ C-a C-k RET");
    typing(&mut e, 1, "/editor.pairs\n");
    keys(&mut e, "RET C-a C-k");
    typing(&mut e, 1, "[\"「」\"]\n");
    assert!(file().contains("pairs = [\"「」\"]\n"), "{}", file());
    // 変えたものだけ
    keys(&mut e, "/ C-a C-k RET c");
    let n = text(&e).lines().filter(|l| l.starts_with('▸')).count();
    assert_eq!(n, 4, "{}", text(&e));
    // 設定のファイルのその行へ
    keys(&mut e, "o");
    assert_eq!((e.cur(1).name.as_str(), here(&e).as_str()), ("config.toml", "tab_width = 2 # 幅"));
    // 直している途中なら書き込まない
    typing(&mut e, 1, "#");
    let r = eval(&mut e, "(save-setting! \"editor.tab_width\" 5)");
    assert!(r.contains("未保存") || echo(&e).contains("未保存"), "{r} / {}", echo(&e));
    keys(&mut e, "C-_");
    eval(&mut e, "(save-setting! \"editor.tab_width\" 5)");
    assert!(file().contains("tab_width = 5 # 幅"));
    assert_eq!(e.views[&1].settings.tab_width, 5);
    assert!(text(&e).contains("tab_width = 5 # 幅"), "開いているバッファも読み直す");
}

#[test]
fn 設定の一覧でモードとプロファイルとキーを変える() {
    let (mut e, _t) = ext_ed("", "(define-command! \"my-cmd\" \"自分の\" (lambda () 1))");
    e.resize(1, 100, 300);
    let t = Tmp::new("customize-place");
    let conf = t.path("config.toml");
    let start = "[editor]\ntab_width = 4\n\n[mode.rust.editor]\ntab_width = 3 # 幅\n\n[keys]\n\"C-z\" = \"undo\"\n";
    std::fs::write(&conf, start).unwrap();
    e.set_config_paths(vec![conf.clone()]);
    let file = || std::fs::read_to_string(&conf).unwrap();
    let here = |e: &Editor| {
        let (b, p) = (e.buf(1), e.point(1));
        b.slice(p..b.line_end(b.line_of(p))).split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let pick = |e: &mut Editor, key: &str, s: &str| {
        keys(e, key);
        keys(e, "C-a C-k");
        typing(e, 1, &format!("{s}\n"));
    };
    mx(&mut e, "customize");
    // モードの表では、変えられる設定だけを並べ、書いてある値に印を付ける
    pick(&mut e, "t", "[mode.rust]");
    let s = text(&e);
    assert!(s.contains("\n書く所: [mode.rust]\n") && !s.contains("[colors]") && !s.contains("[keys]"), "{s}");
    assert_eq!(here(&e), "▸ tab_width 3 config.toml:5", "{s}");
    pick(&mut e, "RET", "2");
    assert_eq!(echo(&e), "[mode.rust] の editor.tab_width は 2 になった");
    keys(&mut e, "n n RET");
    assert_eq!(file(), start.replace("= 3 # 幅\n", "= 2 # 幅\nindent_tabs = true\n"));
    assert_eq!(e.views[&1].settings.tab_width, 4, "基本の値は変わらない");
    keys(&mut e, "d p p d");
    assert_eq!(file(), start.replace("tab_width = 3 # 幅\n", ""));
    assert_eq!(here(&e), "▸ tab_width 4 config.toml:2", "書いていなければ、基本の値を見せる");
    keys(&mut e, "a");
    assert!(echo(&e).starts_with("[mode.rust] ではキーを割り当てられない"), "{}", echo(&e));
    // 無いモード
    pick(&mut e, "t", "[mode.python]");
    pick(&mut e, "RET", "6");
    assert!(file().ends_with("\n[mode.python.editor]\ntab_width = 6\n"), "{}", file());
    // 新しいプロファイル
    pick(&mut e, "t", "新しいプロファイル…");
    typing(&mut e, 1, "win\nwindows, linux\nWezTerm\n\n");
    assert!(
        file().ends_with("\n[profile.win]\nwhen = { os = [\"windows\", \"linux\"], term = \"WezTerm\" }\n"),
        "{}",
        file()
    );
    let s = text(&e);
    assert!(
        s.contains("\n書く所: [profile.win]  (os = windows, linux  term = WezTerm)\n") && !s.contains("[lsp]"),
        "{s}"
    );
    pick(&mut e, "RET", "5");
    assert!(file().ends_with(" }\neditor.tab_width = 5\n"), "{}", file());
    // 条件を変える。変えると書いてある設定が誤りになるなら、書き込まない
    keys(&mut e, "w C-a C-k RET");
    keys(&mut e, "C-a C-k RET RET");
    assert!(file().contains("[profile.win]\nwhen = {") && !file().contains("WezTerm"), "{}", file());
    pick(&mut e, "/", "files.new_file_coding");
    pick(&mut e, "RET", "utf-8-dos");
    let now = file();
    keys(&mut e, "w RET");
    typing(&mut e, 1, "rex\n\n");
    assert!(echo(&e).contains("term"), "{}", echo(&e));
    assert_eq!(file(), now);
    // キー
    pick(&mut e, "/", "");
    pick(&mut e, "t", "基本の設定");
    pick(&mut e, "a", "C-c  .");
    typing(&mut e, 1, "my-cmd\n");
    assert_eq!((echo(&e).as_str(), here(&e).as_str()), ("C-c . を my-cmd に割り当てた", "C-c . my-cmd config.toml:8"));
    assert!(file().contains("\"C-z\" = \"undo\"\n\"C-c .\" = \"my-cmd\"\n"), "{}", file());
    let k = |e: &Editor, s: &str| e.keymap.lookup(&keymap::parse_keys(s).unwrap());
    assert_eq!(k(&e, "C-c ."), keymap::Lookup::Ext("my-cmd".into()));
    keys(&mut e, "RET C-a C-k");
    typing(&mut e, 1, "redo\n");
    keys(&mut e, "u");
    assert!(file().contains("\"C-c .\" = \"\"\n") && here(&e).contains("（割り当てなし）"), "{}", file());
    keys(&mut e, "d");
    assert!(!file().contains("C-c ."), "{}", file());
    // 既定のキーを変えたら、既定も見せる。プレフィックスとの重なりは断る
    pick(&mut e, "a", "C-x C-b");
    typing(&mut e, 1, "my-cmd\n");
    assert!(here(&e).ends_with("（既定は list-buffers）"), "{}", here(&e));
    let now = file();
    pick(&mut e, "a", "C-x");
    typing(&mut e, 1, "undo\n");
    assert!(echo(&e).contains("C-x"), "{}", echo(&e));
    assert_eq!(file(), now);
}

#[test]
fn 設定のファイルが無ければ雛形から作り_勝つ値があれば知らせる() {
    let (mut e, _t) = ext_ed("", "");
    let t = Tmp::new("customize-new");
    let conf = t.path("sub/config.toml");
    e.set_config_paths(vec![conf.clone()]);
    assert_eq!(eval(&mut e, "(save-setting! \"editor.tab_width\" 'default)"), "#true");
    assert!(!conf.exists(), "変わらなければ作らない");
    assert_eq!(eval(&mut e, "(save-setting! 'colors.theme \"nord\")"), "#true");
    let s = std::fs::read_to_string(&conf).unwrap();
    assert!(s.contains("\n[colors]\n") && s.contains("\ntheme = \"nord\"\n") && s.contains("\n# [editor]\n"), "{s}");
    let os = std::env::consts::OS;
    std::fs::write(&conf, format!("[profile.x]\nwhen = {{ os = \"{os}\" }}\neditor.tab_width = 3\n")).unwrap();
    e.check_config();
    assert_eq!(eval(&mut e, "(save-setting! \"editor.tab_width\" 5)"), "#false");
}

#[test]
fn latex_の文献へ移る() {
    let t = Tmp::new("cite-link");
    std::fs::write(t.path("r.bib"), "% x\n@book{k, author={Donald Knuth}, title={TeX}, year=1984}\n").unwrap();
    let tex = "\\section{一}\n\n前 \\cite{k} と \\cite{b}\n\n\\tableofcontents\n\n\\bibliography{r}\n\n\\begin{thebibliography}{9}\n\\bibitem{b} 中\n\\end{thebibliography}\n";
    let mut e = link_ed(&t, "a.tex", tex);
    let here = |e: &Editor| {
        let (b, p) = (e.buf(1), e.point(1));
        b.slice(p..b.line_end(b.line_of(p))).to_string()
    };
    // プレビューの中では、参照と文献を行き来する
    keys(&mut e, "M-< TAB RET");
    assert!(here(&e).starts_with("[1] Donald Knuth."), "{}", here(&e));
    keys(&mut e, "RET");
    assert!(here(&e).starts_with("[1] と"), "{}", here(&e));
    // 目次から見出しへ
    keys(&mut e, "M-> C-r 一 RET RET");
    assert_eq!(here(&e).trim_start(), "一");
    assert_eq!(lc(&e).0, 0);
    // 元の文書では、\\bibitem か BibTeX のファイルへ
    keys(&mut e, "C-x o M-< C-s { b RET C-c C-o");
    assert_eq!(here(&e), "\\bibitem{b} 中");
    keys(&mut e, "M-< C-s { k RET C-c C-o");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("r.bib", (1, 0)));
}

#[test]
fn latex_の分けたファイルの中の_label_へ移る() {
    let t = Tmp::new("tex-input-link");
    std::fs::write(t.path("b.tex"), "\\section{章}\nあ\n\nい\n\n\\section{次}\\label{s}\nう\n").unwrap();
    let mut e = link_ed(&t, "a.tex", "前 \\ref{s}\n\n\\input{b}\n\n後\n");
    let here = |e: &Editor| {
        let (b, p) = (e.buf(1), e.point(1));
        b.slice(p..b.line_end(b.line_of(p))).trim().to_string()
    };
    // プレビューの中では、つないだ見出しへ
    keys(&mut e, "M-< TAB RET");
    assert_eq!(here(&e), "次");
    // 元の \\input の行では、読み込んだ所の初めに、その後ろの空の行では終わりに追従する
    keys(&mut e, "C-x o M-< C-n C-n");
    let _ = screen_trim(&mut e);
    e.preview_tick(std::time::Instant::now());
    keys(&mut e, "C-x o");
    assert_eq!(here(&e), "章");
    // 元の文書では、書いてあるファイルへ
    keys(&mut e, "C-x o M-< C-s { s RET C-c C-o");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("b.tex", (5, 0)));
}

#[test]
fn 続くキーの一覧を出す() {
    let (mut e, _t) = ext_ed("", "(set-prefix-name! \"C-c z\" \"自分の\")");
    e.resize(1, 80, 24);
    let later = |s: u64| std::time::Instant::now() + std::time::Duration::from_secs(s);
    // 既定では出さない
    keys(&mut e, "C-x");
    assert_eq!(e.which_key_tick(later(9)), None);
    assert_eq!(screen_trim(&mut e)[21], "");
    keys(&mut e, "C-g");
    set(&mut e, "which_key.enabled = true");
    e.global.which_key_enabled = true;
    let k = |s: &str| keymap::parse_keys(s).unwrap();
    e.keymap.set(&k("C-c z a"), Some(keymap::Bound::from_name("dup"))).unwrap();
    keys(&mut e, "C-x r");
    assert!(e.which_key_tick(later(0)).is_some(), "待っている間は出さない");
    assert!(!screen_trim(&mut e).iter().any(|l| l.contains("yank-rectangle")));
    assert_eq!(e.which_key_tick(later(2)), None);
    let rows = screen_trim(&mut e);
    let top = rows.iter().position(|l| l.contains("clear-rectangle")).unwrap();
    assert_eq!(top, 19, "エコー領域の上に: {rows:#?}");
    assert!(rows[19].trim_start().starts_with("c clear-rectangle"), "{rows:#?}");
    assert!(rows[19..23].join(" ").contains("M-w copy-rectangle-as-kill"), "{rows:#?}");
    assert_eq!(rows[23], "C-x r-");
    // 打てば消える
    keys(&mut e, "C-g");
    assert!(!screen_trim(&mut e).iter().any(|l| l.contains("clear-rectangle")));
    // まとまりの名前
    let b = e.views[&1].buf;
    let next = |e: &Editor, s: &str| -> Vec<String> {
        let f = |n: whichkey::NextKey| format!("{} {}{}", n.key, if n.prefix { "+" } else { "" }, n.name);
        e.next_keys(b, &k(s)).into_iter().map(f).collect()
    };
    let x = next(&e, "C-x");
    assert!(x.contains(&"r +矩形".into()) && x.contains(&"C-f find-file".into()), "{x:?}");
    assert!(next(&e, "C-c").contains(&"z +自分の".into()));
    // 狭ければ、残りの数を出す
    e.resize(1, 40, 10);
    keys(&mut e, "C-x");
    e.which_key_tick(later(2));
    let rows = screen_trim(&mut e);
    assert!(rows[7].contains("個（C-h b）") || rows[8].contains("個（C-h b）"), "{rows:#?}");
}

#[test]
fn 計算機() {
    let (mut e, _t) = ext_ed("a 1,200 b -3.5\n", "");
    e.global.clipboard_os = false;
    e.resize(1, 60, 24);
    keys(&mut e, "C-x * c");
    assert_eq!(e.cur(1).name, "*Calculator*");
    // 行ごと（題と、終わりの . を除く）
    let stack = |e: &Editor| {
        let t = text(e);
        let ls: Vec<String> = t.lines().map(str::to_string).collect();
        ls[1..ls.len() - 1].iter().map(|l| l[l.find(':').unwrap() + 1..].trim().to_string()).collect::<Vec<_>>()
    };
    keys(&mut e, "1 2 RET 3 + 4 *");
    assert_eq!(stack(&e), ["60"]);
    keys(&mut e, "1 e - 3 * ' $ / 7 RET");
    assert_eq!(stack(&e), ["0.06", "0.00857142857143"]);
    keys(&mut e, "TAB DEL 7 * RET");
    assert_eq!(stack(&e), ["0.06", "0.06"], "丸めずに持つ");
    keys(&mut e, "U U U");
    assert_eq!(stack(&e), ["0.00857142857143"]);
    keys(&mut e, "D DEL DEL 1 SPC 2 SPC 3 SPC C-u 3 + 1 6 # f f SPC d 6");
    assert_eq!(stack(&e), ["16#6", "16#FF"]);
    assert!(text(&e).starts_with("計算機  12 桁, 度, 16 進\n"), "{}", text(&e));
    keys(&mut e, "d 0 DEL DEL 3 0 S 1 I S H L");
    assert_eq!(stack(&e), ["0.5", "1.95424250944"]);
    keys(&mut e, "C-u 2 DEL /");
    assert_eq!(echo(&e), "積んである数が足りない");
    keys(&mut e, "1 SPC 0 /");
    assert_eq!((echo(&e).as_str(), stack(&e).len()), ("0 で割った", 2));
    // 開く前のバッファに入れる
    keys(&mut e, "DEL 2 / y");
    keys(&mut e, "q");
    assert!(e.bufs.values().any(|b| b.buf.text().starts_with("0.5a 1,200")), "{}", echo(&e));
    // リージョンの数を積む
    let (mut e, _t) = ext_ed("a 1,200 b -3.5\n", "");
    keys(&mut e, "C-x h C-x * g");
    assert_eq!(stack(&e), ["1200", "-3.5"]);
    // 1 回だけの計算
    let (mut e, _t) = ext_ed("x", "");
    e.global.clipboard_os = false;
    keys(&mut e, "C-x * q 2 ^ 8 - 1 RET");
    assert_eq!(echo(&e), "2^8-1 => 255  (16#FF, 8#377, 2#11111111)");
    keys(&mut e, "C-y C-u C-x * q 1 / 4 RET");
    assert_eq!(text(&e), "2550.25x");
}

/// Org のバッファ（拡張つき）
fn org_ed(text: &str) -> (Editor, Tmp) {
    let (mut e, t) = lang_ed("a.org");
    e.global.org_bullets.clear();
    e.resize(1, 60, 24);
    e.cur_mut(1).buf.edit(0..0, text);
    keys(&mut e, "M-<");
    (e, t)
}

#[test]
fn org_の見出しを畳む() {
    let text = "前\n* A\na1\n** A1\nx\n** A2\n*** A2a\ny\n* B\nb\n";
    let (mut e, _t) = org_ed(text);
    let shown = |e: &mut Editor| {
        let rows = screen_trim(e);
        rows[..22].iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>()
    };
    keys(&mut e, "C-n TAB");
    assert_eq!(shown(&mut e), ["前", "* A…", "* B", "b"]);
    keys(&mut e, "TAB");
    assert_eq!(shown(&mut e), ["前", "* A", "a1", "** A1…", "** A2…", "* B", "b"]);
    keys(&mut e, "TAB");
    assert_eq!(shown(&mut e).len(), 10);
    // 全体
    keys(&mut e, "S-TAB");
    assert_eq!(shown(&mut e), ["前", "* A…", "* B…"]);
    keys(&mut e, "S-TAB");
    assert_eq!(shown(&mut e), ["前", "* A…", "** A1…", "** A2", "*** A2a…", "* B…"]);
    keys(&mut e, "S-TAB");
    assert_eq!((shown(&mut e).len(), echo(&e).as_str()), (10, "すべて見せる"));
    // 移動
    let at = |e: &Editor| e.cur(1).buf.line(lc(e).0);
    keys(&mut e, "M-< C-c C-n C-c C-n C-c C-n");
    assert_eq!(at(&e), "** A2");
    keys(&mut e, "C-c C-b");
    assert_eq!(at(&e), "** A1");
    keys(&mut e, "C-c C-b");
    assert!(echo(&e).contains("この段の見出し"), "{}", echo(&e));
    keys(&mut e, "C-c C-u C-c C-f");
    assert_eq!(at(&e), "* B");
    keys(&mut e, "C-c C-p C-c C-u");
    assert_eq!(at(&e), "** A2");
    // 畳んだまま動かす。段を変える
    keys(&mut e, "TAB M-<up>");
    assert_eq!(shown(&mut e), ["前", "* A", "a1", "** A2…", "** A1", "x", "* B", "b"]);
    assert_eq!(at(&e), "** A2");
    keys(&mut e, "M-<right>");
    assert!(text_of(&e).contains("*** A2\n**** A2a\ny\n** A1"), "畳んでいれば、下の段も: {}", text_of(&e));
    keys(&mut e, "C-/ C-c C-n M-<left>");
    assert!(text_of(&e).contains("\n* A1\nx\n"), "{}", text_of(&e));
    keys(&mut e, "M-<left>");
    assert_eq!(echo(&e), "これより上の段は無い");
    // 加える
    keys(&mut e, "M-RET");
    typing(&mut e, 1, "新しい");
    assert!(text_of(&e).contains("* A1\nx\n* 新しい\n* B"), "{}", text_of(&e));
}

fn text_of(e: &Editor) -> String {
    e.cur(1).buf.text()
}

#[test]
fn org_の見出しを記号で見せる() {
    let (mut e, _t) = org_ed("* A\n** B\n***** E\n*太字*\n");
    e.global.org_bullets = "◉○✸✿".into();
    let rows = screen_trim(&mut e);
    assert_eq!(rows[..4], ["◉ A", " ○ B", "    ◉ E", "*太字*"], "足りない段は、始めに戻る");
    // 中身とポイントの動きは変わらない
    keys(&mut e, "C-n C-f C-f C-f x");
    assert_eq!(text_of(&e), "* A\n** xB\n***** E\n*太字*\n");
    // 幅が曖昧な文字を 2 桁にするときも、桁が合う
    set(&mut e, "[display]\nambiguous_width = 2\n");
    screen_trim(&mut e);
    assert_eq!(cursor(&mut e), (5, 1));
    keys(&mut e, "C-p");
    assert_eq!(lc(&e), (0, 3), "◉ が 2 桁なので、行の終わりの手前まで");
    e.global.org_bullets.clear();
    assert_eq!(screen_trim(&mut e)[1], "** xB");
}

#[test]
fn org_のリンクを開き_プレビューを出す() {
    let t = Tmp::new("org-links");
    std::fs::write(t.path("b.org"), "x\n* 先\ny\n").unwrap();
    let mut e = link_ed(&t, "a.org", "[[*節]] [[file:b.org::*先][b]]\n\n* 節\n本文\n");
    assert!(e.buffer_by_name("*Preview: a.org*").is_some());
    keys(&mut e, "o M-< C-c C-o");
    assert_eq!(lc(&e), (2, 0));
    keys(&mut e, "M-< C-s [ [ f RET C-c C-o");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("b.org", (1, 0)));
}

#[test]
fn org_の予定の一覧() {
    let t = Tmp::new("org-agenda");
    let today = crate::orgdoc::Date::today();
    let day = |n| today.add_days(n).stamp();
    let work = format!(
        "* TODO [#A] 会議 :a:\nSCHEDULED: <{} 10:00>\n* TODO 遅れた\nSCHEDULED: <{}>\n* TODO 締切\nDEADLINE: <{}>\n* 日付なし\n",
        day(0),
        day(-30),
        day(5)
    );
    std::fs::write(t.path("work.org"), &work).unwrap();
    std::fs::write(t.path("b.org"), "#+CATEGORY: 家\n* TODO 掃除 :b:\n").unwrap();
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 80, 30);
    e.global.org_agenda_files = vec![t.path("").display().to_string(), t.path("none.org").display().to_string()];
    mx(&mut e, "org-agenda");
    keys(&mut e, "a");
    assert_eq!(e.cur(1).name, "*Org Agenda*");
    keys(&mut e, "d");
    let head =
        format!("{} ({})  今日", today.iso(), ["日", "月", "火", "水", "木", "金", "土"][today.weekday() as usize]);
    assert_eq!(
        text(&e).lines().map(str::trim_end).collect::<Vec<_>>(),
        [
            "1 日の予定",
            &head,
            "  work:       10:00       予定            TODO [#A] 会議  :a:",
            "  work:                   予定 30 日前    TODO 遅れた",
            "  work:                   締切まで 5 日   TODO 締切",
        ]
    );
    // 一覧から変える（ファイルは保存しない）
    keys(&mut e, "M-< n n t");
    assert!(text(&e).contains("DONE 遅れた") || !text(&e).contains("遅れた"), "{}", text(&e));
    let b = &e.bufs[&e.buffer_by_name("work.org").unwrap()];
    assert!(b.buf.text().contains("* DONE 遅れた\n") && b.buf.is_modified(), "{}", b.buf.text());
    keys(&mut e, "M-< n C-c C-s");
    typing(&mut e, 1, "+1");
    keys(&mut e, "RET");
    assert!(!text(&e).contains("会議"), "明日に移した: {}", text(&e));
    keys(&mut e, "f");
    assert!(text(&e).contains("会議"));
    keys(&mut e, "M-< n RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("work.org", (0, 0)));
    // TODO の一覧とタグ
    mx(&mut e, "org-todo-list");
    assert!(text(&e).starts_with("TODO の一覧（3 個）\n  work:       TODO [#A] 会議"), "{}", text(&e));
    assert!(text(&e).contains("  家:         TODO 掃除"));
    keys(&mut e, "/ b RET");
    assert_eq!(text(&e), "TODO の一覧（1 個）  （タグ: b）\n  家:         TODO 掃除  :b:\n");
    keys(&mut e, "/ RET M-< n , c");
    assert!(e.bufs[&e.buffer_by_name("work.org").unwrap()].buf.text().starts_with("* TODO [#C] 会議"));
}

#[test]
fn org_の_todo_と日付() {
    let (mut e, _t) = org_ed("* 仕事 [0/2]\n** TODO a\n** b :x:\n");
    keys(&mut e, "C-n C-c C-t");
    assert_eq!(text_of(&e), "* 仕事 [1/1]\n** DONE a\n** b :x:\n");
    keys(&mut e, "C-c C-t C-n C-c C-t C-c , a");
    assert_eq!(text_of(&e), "* 仕事 [0/1]\n** a\n** TODO [#A] b :x:\n");
    keys(&mut e, "C-c , SPC C-c C-q C-a C-k");
    typing(&mut e, 1, "home:shop");
    keys(&mut e, "RET");
    assert!(text_of(&e).ends_with("** TODO b :home:shop:\n"), "{}", text_of(&e));
    // 予定と締め切り
    keys(&mut e, "C-c C-s");
    typing(&mut e, 1, "2027-01-08 9:00");
    keys(&mut e, "RET C-c C-d");
    typing(&mut e, 1, "2027/01/10");
    keys(&mut e, "RET");
    assert!(
        text_of(&e).ends_with("\nDEADLINE: <2027-01-10 Sun> SCHEDULED: <2027-01-08 Fri 9:00>\n"),
        "{}",
        text_of(&e)
    );
    keys(&mut e, "C-u C-c C-d");
    assert!(text_of(&e).ends_with(":\nSCHEDULED: <2027-01-08 Fri 9:00>\n"), "{}", text_of(&e));
    keys(&mut e, "C-u C-c C-s");
    assert!(text_of(&e).ends_with(":home:shop:\n"));
    keys(&mut e, "C-c C-s x y z RET");
    assert_eq!(echo(&e), "日付として読めない: xyz");
    keys(&mut e, "M-> C-c !");
    typing(&mut e, 1, "2027-01-08");
    keys(&mut e, "RET");
    assert!(text_of(&e).ends_with("[2027-01-08 Fri]"));
    // 繰り返す予定は、済ませると次の日になる
    let (mut e, _t) = org_ed("#+TODO: 未 | 済\n* 未 掃除\n  SCHEDULED: <2026-01-05 Mon +1w>\n");
    keys(&mut e, "C-n C-c C-t");
    assert_eq!(text_of(&e), "#+TODO: 未 | 済\n* 未 掃除\n  SCHEDULED: <2026-01-12 Mon +1w>\n");
    // 語を選ぶ
    keys(&mut e, "C-u C-c C-t");
    typing(&mut e, 1, "-");
    keys(&mut e, "RET");
    assert!(text_of(&e).contains("\n* 掃除\n"), "{}", text_of(&e));
}

#[test]
fn org_の_shift_と矢印() {
    let (mut e, _t) = org_ed("#+TODO: TODO IN-PROGRESS | DONE\n* TODO hoge\n本文\n- a\n- b\n<2026-12-31 Thu 10:00>\n");
    let line = |e: &Editor, n: usize| text_of(e).lines().nth(n).unwrap().to_string();
    keys(&mut e, "C-n S-<right>");
    assert_eq!((line(&e, 1).as_str(), echo(&e).as_str()), ("* IN-PROGRESS hoge", "IN-PROGRESS"));
    keys(&mut e, "S-<right> S-<right>");
    assert_eq!(line(&e, 1), "* hoge", "済んだ語の次は、語なし");
    keys(&mut e, "S-<left>");
    assert_eq!(line(&e, 1), "* DONE hoge");
    keys(&mut e, "S-<left>");
    assert_eq!(line(&e, 1), "* IN-PROGRESS hoge");
    // 優先度
    keys(&mut e, "S-<up>");
    assert_eq!(line(&e, 1), "* IN-PROGRESS [#B] hoge");
    keys(&mut e, "S-<up> S-<up>");
    assert_eq!(line(&e, 1), "* IN-PROGRESS hoge");
    // 本文では、ふつうに動く
    keys(&mut e, "C-a C-n S-<right>");
    assert_eq!(lc(&e), (2, 1));
    keys(&mut e, "S-<down>");
    assert_eq!(lc(&e).0, 3);
    // リスト
    keys(&mut e, "S-<right>");
    assert_eq!((line(&e, 3), line(&e, 4)), ("+ a".into(), "+ b".into()));
    keys(&mut e, "S-<left> S-<left>");
    assert_eq!((line(&e, 3), line(&e, 4)), ("1. a".into(), "2. b".into()));
    keys(&mut e, "S-<down>");
    assert_eq!(lc(&e).0, 4);
    // 日付
    keys(&mut e, "C-n C-a S-<right>");
    assert_eq!(line(&e, 5), "<2027-01-01 Fri 10:00>");
    keys(&mut e, "C-e C-b C-b S-<up>");
    assert_eq!(line(&e, 5), "<2027-01-01 Fri 10:05>");
}

#[test]
fn org_の_todo_の語を設定で決める() {
    let (mut e, t) = org_ed("* TODO a\n");
    e.set_config_paths(vec![t.path("config.toml")]);
    std::fs::write(t.path("config.toml"), "[org]\ntodo_keywords = [\"TODO 作業中(w) | DONE\"]\n").unwrap();
    e.check_config();
    keys(&mut e, "C-c C-t");
    assert_eq!(text_of(&e), "* 作業中 a\n");
    keys(&mut e, "S-<right> S-<right> S-<right>");
    assert_eq!(text_of(&e), "* TODO a\n");
    // 文書の行が先
    let end = e.buf(1).len_bytes();
    e.cur_mut(1).buf.edit(end..end, "#+TODO: TODO WIP | DONE\n");
    keys(&mut e, "S-<right>");
    assert!(text_of(&e).starts_with("* WIP a\n"), "{}", text_of(&e));
}

#[test]
fn shift_の付いたキーは_割り当てが無ければ_shift_なしで動く() {
    let (mut e, t) = ext_ed("abc\ndef\n", "(define-command! \"mark\" \"x\" (lambda () (insert! \"!\")))");
    e.set_config_paths(vec![t.path("config.toml")]);
    std::fs::write(t.path("config.toml"), "[keys]\n\"S-<right>\" = \"mark\"\n\"C-c S-<up>\" = \"mark\"\n").unwrap();
    e.check_config();
    let right = KeyEv::plain(Key::Right);
    e.key_shift(1, 0, &right, true);
    assert_eq!(text(&e), "!abc\ndef\n");
    e.key_shift(1, 0, &right, false);
    assert_eq!((text(&e).as_str(), lc(&e)), ("!abc\ndef\n", (0, 2)));
    e.key_shift(1, 0, &KeyEv::plain(Key::Down), true);
    assert_eq!(lc(&e), (1, 2), "割り当てが無ければ、下へ");
    keys(&mut e, "C-c");
    e.key_shift(1, 0, &KeyEv::plain(Key::Up), true);
    assert_eq!(text(&e), "!abc\nde!f\n");
    // マクロにも残る
    keys(&mut e, "C-x (");
    e.key_shift(1, 0, &right, true);
    keys(&mut e, "C-x )");
    mx(&mut e, "kmacro-end-and-call-macro");
    assert_eq!(text(&e), "!abc\nde!!!f\n");
}

#[test]
fn org_のリストと表() {
    let (mut e, _t) = org_ed("* 買う [/]\n- [ ] 牛乳\n  低脂肪\n- [ ] 卵\n");
    keys(&mut e, "C-n C-c C-c");
    assert_eq!(text_of(&e), "* 買う [1/2]\n- [X] 牛乳\n  低脂肪\n- [ ] 卵\n");
    keys(&mut e, "M-RET");
    typing(&mut e, 1, "パン");
    assert_eq!(text_of(&e), "* 買う [1/3]\n- [X] 牛乳\n  低脂肪\n- [ ] パン\n- [ ] 卵\n");
    keys(&mut e, "M-<up>");
    assert_eq!(text_of(&e), "* 買う [1/3]\n- [ ] パン\n- [X] 牛乳\n  低脂肪\n- [ ] 卵\n");
    keys(&mut e, "C-n M-<right>");
    assert!(text_of(&e).contains("\n  - [X] 牛乳\n    低脂肪\n"), "{}", text_of(&e));
    keys(&mut e, "M-<left> C-c - C-c -");
    assert_eq!(
        text_of(&e),
        "* 買う [1/3]\n1. [ ] パン\n2. [X] 牛乳\n   低脂肪\n3. [ ] 卵\n".replace("   低脂肪", "  低脂肪")
    );
    keys(&mut e, "M-RET");
    assert!(text_of(&e).contains("低脂肪\n3. [ ] \n4. [ ] 卵"), "{}", text_of(&e));
    // 表
    let (mut e, _t) = org_ed("|名前|数|\n|-\n|りんご|3\n");
    typing(&mut e, 1, "");
    keys(&mut e, "C-f TAB");
    assert_eq!(text_of(&e), "| 名前   | 数 |\n|--------+----|\n| りんご |  3 |\n");
    assert_eq!(e.cur(1).buf.line(0)[e.point(1)..].chars().next(), Some('数'));
    keys(&mut e, "TAB");
    assert_eq!(lc(&e), (2, 2), "横線は飛ばす");
    keys(&mut e, "TAB TAB");
    assert_eq!(text_of(&e).lines().count(), 4, "最後のセルの次は、新しい行");
    typing(&mut e, 1, "梨");
    keys(&mut e, "TAB 1 0 S-TAB");
    assert!(text_of(&e).ends_with("| 梨     | 10 |\n"), "{}", text_of(&e));
    assert_eq!(lc(&e), (3, 2));
    keys(&mut e, "M-<up> M-<right>");
    assert_eq!(text_of(&e), "| 数 | 名前   |\n|----+--------|\n| 10 | 梨     |\n|  3 | りんご |\n");
    keys(&mut e, "C-c -");
    assert_eq!(text_of(&e).lines().nth(3), Some("|----+--------|"));
}

#[test]
fn 行を畳む() {
    let (mut e, _t) = ext_ed(&(1..=30).map(|i| format!("l{i}\n")).collect::<String>(), "");
    e.resize(1, 20, 8);
    keys(&mut e, "M-<");
    eval(&mut e, "(begin (fold-lines! 2 5) (fold-lines! 8 20))");
    assert_eq!(screen_trim(&mut e)[..6], ["l1", "l2…", "l6", "l7", "l8…", "l21"]);
    // 上下は飛び越す
    keys(&mut e, "C-n C-n");
    assert_eq!(lc(&e).0, 5);
    keys(&mut e, "C-p");
    assert_eq!(lc(&e).0, 1);
    keys(&mut e, "C-u 4 C-n");
    assert_eq!(lc(&e).0, 20);
    // 横に動けば、向こう側へ
    keys(&mut e, "C-b");
    assert_eq!(lc(&e), (7, 2));
    keys(&mut e, "C-f");
    assert_eq!(lc(&e), (20, 0));
    // スクロールとページめくり
    keys(&mut e, "C-u 7 C-n");
    assert_eq!(screen_trim(&mut e)[..4], ["l25", "l26", "l27", "l28"]);
    keys(&mut e, "M-v");
    assert_eq!(screen_trim(&mut e)[..5], ["l21", "l22", "l23", "l24", "l25"]);
    keys(&mut e, "M-v");
    assert_eq!(screen_trim(&mut e)[..5], ["l2…", "l6", "l7", "l8…", "l21"], "見えている行の数だけ戻る");
    keys(&mut e, "M-<");
    assert_eq!(screen_trim(&mut e)[4], "l8…");
    // 行を加えても追従する。見出しの行の終わりで改行しても、隠した所はそのまま
    keys(&mut e, "RET M-<");
    assert_eq!(screen_trim(&mut e)[..4], ["", "l1", "l2…", "l6"]);
    keys(&mut e, "C-/ C-n C-e RET");
    assert_eq!(screen_trim(&mut e)[..5], ["l1", "l2", "…", "l6", "l7"]);
    keys(&mut e, "C-/");
    // 中へ飛べば開く
    keys(&mut e, "M-g g 1 0 RET");
    assert_eq!(lc(&e).0, 9);
    let rows = screen_trim(&mut e);
    assert!(rows.contains(&"l10".to_string()) && rows.contains(&"l9".to_string()), "{rows:?}");
    assert_eq!(eval(&mut e, "(line-folded? 8)"), "#false");
    assert_eq!(eval(&mut e, "(list (line-folded? 2) (line-hidden? 3) (line-hidden? 6))"), "(#true #true #false)");
    // 畳むと、中のポイントは見出しへ
    keys(&mut e, "M-g g 1 5 RET");
    eval(&mut e, "(fold-lines! 12 18)");
    assert_eq!(lc(&e).0, 11);
    eval(&mut e, "(unfold-lines! 1 30)");
    assert!(e.cur(1).folds.is_none());
    // 最後まで畳んだとき
    eval(&mut e, "(fold-lines! 25 31)");
    keys(&mut e, "M-> C-p");
    assert_eq!(lc(&e).0, 24);
}

#[test]
fn バッファの式を評価する() {
    let (mut e, t) = ext_ed("", "(define seed 7)\n(define (twice n) (* n 2))");
    e.resize(1, 70, 24);
    mx(&mut e, "steel-interaction");
    assert_eq!(e.cur(1).name, "*steel*");
    assert!(!e.cur(1).buf.is_modified() && mode_line(&mut e).contains("(Steel Interaction)"), "{}", mode_line(&mut e));
    let head = text(&e);
    let body = |e: &Editor| text(e).strip_prefix(&head).unwrap().to_string();
    typing(&mut e, 1, "(twice seed)");
    keys(&mut e, "C-j");
    assert_eq!(body(&e), "(twice seed)\n14\n");
    // 画面への出力も入れる。値の無い式は何も入れない。後ろの空白があってもよい
    typing(&mut e, 1, "(begin (display \"a\") '(\"b\" c)) ");
    keys(&mut e, "C-j");
    typing(&mut e, 1, "(define x \"s\")");
    keys(&mut e, "C-j");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-j");
    let want = "(twice seed)\n14\n(begin (display \"a\") '(\"b\" c))\na\n'(\"b\" c)\n(define x \"s\")\nx\n\"s\"\n";
    assert_eq!(body(&e), want);
    // 1 回の undo で戻る。誤りは、何も入れずに知らせる
    keys(&mut e, "C-/");
    assert!(body(&e).ends_with("\nx"), "{}", body(&e));
    typing(&mut e, 1, " (car 1)");
    let before = body(&e);
    keys(&mut e, "C-j");
    assert_eq!(body(&e), before);
    assert!(echo(&e).contains("car expected"), "{}", echo(&e));
    // もう一度呼べば、同じバッファへ
    keys(&mut e, "C-x b RET");
    mx(&mut e, "steel-interaction");
    assert_eq!(body(&e), before);

    // Scheme のファイル
    std::fs::write(t.path("a.scm"), "(define (f n)\n  (+ n 1))\n(f 2)\n'(a b)\n").unwrap();
    e.find_file(1, &t.path("a.scm"), false);
    keys(&mut e, "M-< C-n C-M-x");
    assert_eq!(echo(&e), "評価した");
    keys(&mut e, "C-n C-e C-x C-e");
    assert_eq!(echo(&e), "3");
    keys(&mut e, "C-n C-e C-x C-e");
    assert_eq!(echo(&e), "'(a b)", "引用の印も含める");
    keys(&mut e, "C-u C-x C-e");
    assert!(text(&e).ends_with("'(a b)'(a b)\n"));
    keys(&mut e, "C-/");
    mx(&mut e, "eval-buffer");
    assert_eq!(echo(&e), "'(a b)");
    keys(&mut e, "M-< C-n C-n C-SPC C-e");
    mx(&mut e, "eval-region");
    assert_eq!((echo(&e).as_str(), e.cur(1).mark_active), ("3", false));
    keys(&mut e, "M-< C-x C-e");
    assert_eq!(echo(&e), "ポイントの前に式が無い");
    // コマンドも、その場で作り直せる
    eval(&mut e, "(eval-string \"(define-command! \\\"hi\\\" \\\"\\\" (lambda () (message \\\"one\\\")))\")");
    mx(&mut e, "hi");
    assert_eq!(echo(&e), "one");
}

#[test]
fn プレビューのリンクをたどって開く() {
    let t = Tmp::new("preview-links");
    std::fs::write(t.path("b.md"), "# B\n\ntext\n\n## 設定 1\n\nend\n").unwrap();
    std::fs::write(t.path("c.rs"), "// 1\n// 2\n// 3\n").unwrap();
    let md = "# Top\n\n[the *site* here](https://example.com/a) and http://x.y/z.\n\n| a |\n|---|\n| [cell](#bottom) |\n\n\
              [b](b.md#設定-1) [c](c.rs#L3) [bad](javascript:x) [none](no.md) [away](#nope)\n\n## Bottom\n\nlast\n";
    let mut e = link_ed(&t, "a.md", md);
    let at = |e: &Editor| {
        let p = e.point(1);
        let b = e.buf(1);
        b.slice(p..b.line_end(b.line_of(p))).trim_start().chars().take(4).collect::<String>()
    };
    keys(&mut e, "M-< TAB");
    assert_eq!((at(&e).as_str(), echo(&e).as_str()), ("the ", "https://example.com/a"));
    // 途中で書き方が変わるリンクも 1 つ
    keys(&mut e, "TAB");
    assert_eq!((at(&e).as_str(), echo(&e).as_str()), ("http", "http://x.y/z"), "そのまま書いた URL");
    keys(&mut e, "TAB");
    assert_eq!((at(&e).as_str(), echo(&e).as_str()), ("cell", "#bottom"), "表の中");
    // 端まで行ったら、反対の端から
    keys(&mut e, "S-TAB S-TAB S-TAB");
    assert_eq!(at(&e), "away");
    keys(&mut e, "TAB");
    assert_eq!(at(&e), "the ");
    // リンクの中の空白の上でも
    keys(&mut e, "C-f C-f C-f RET");
    assert_eq!(echo(&e), "OPEN https://example.com/a");
    keys(&mut e, "w");
    assert_eq!(echo(&e), "https://example.com/a をコピーした");
    assert_eq!(e.kill_ring.first().map(String::as_str), Some("https://example.com/a"));
    // 見出しへ（プレビューの中で）。M-, で戻る
    keys(&mut e, "TAB TAB RET");
    assert_eq!(at(&e), "Bott");
    keys(&mut e, "M-,");
    assert_eq!(at(&e), "cell");
    // 開かないもの
    for (name, want) in [
        ("bad", "http、https、mailto のリンクだけ"),
        ("none", "no.md というファイルは無い"),
        ("away", "nope という見出しは無い"),
    ] {
        while !at(&e).starts_with(&name[..3]) {
            keys(&mut e, "TAB");
        }
        keys(&mut e, "RET");
        assert!(echo(&e).contains(want), "{name}: {}", echo(&e));
    }
    // 手元の文書は、元の文書のウィンドウに開き、プレビューも替える
    while at(&e) != "b c " {
        keys(&mut e, "TAB");
    }
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "*Preview: b.md*");
    assert_eq!(at(&e), "設定 1");
    assert_eq!(e.views[&1].wins.others.len(), 1, "ウィンドウは増やさない");
    let b = e.buffer_by_name("b.md").unwrap();
    assert!(e.views[&1].other_window_showing(b).is_some());
    keys(&mut e, "M-,");
    assert_eq!((e.cur(1).name.as_str(), at(&e).as_str()), ("*Preview: a.md*", "b c "));
    // リンクの無い所の RET と、o は、元の文書へ
    keys(&mut e, "o");
    assert_eq!(e.cur(1).name, "a.md");
}

#[test]
fn プレビューから文書でないファイルを開く() {
    let t = Tmp::new("preview-links-rs");
    std::fs::write(t.path("c.rs"), "// 1\n// 2\n// 3\n").unwrap();
    let mut e = link_ed(&t, "a.md", "[c](c.rs#L3)\n");
    keys(&mut e, "M-< TAB RET");
    assert_eq!((e.cur(1).name.as_str(), e.cur(1).buf.line_of(e.point(1))), ("c.rs", 2));
    assert!(e.buffer_by_name("*Preview: a.md*").is_some_and(|p| e.views[&1].shows(p)), "プレビューは残す");
    // 元の文書のウィンドウが無ければ、その場で開く
    let mut e = link_ed(&t, "a.md", "[a](a.md) [c](c.rs)\n");
    keys(&mut e, "C-x 1 M-< TAB RET");
    assert_eq!((e.cur(1).name.as_str(), e.views[&1].wins.others.len()), ("a.md", 0));
}

#[test]
fn 元の文書のリンクを開く() {
    let t = Tmp::new("source-links");
    let mut e = link_ed(&t, "a.adoc", "= T\n\nsee <<two,x>> and https://example.com/b[B].\n\n[#two]\n== Second\n");
    keys(&mut e, "TAB");
    assert_eq!(echo(&e), "#two");
    keys(&mut e, "o M-< C-n C-n");
    // 行の先頭はリンクではない
    keys(&mut e, "C-c C-o");
    assert_eq!(echo(&e), "ここにリンクは無い");
    keys(&mut e, "C-s");
    typing(&mut e, 1, "<<two");
    keys(&mut e, "RET C-c C-o");
    assert_eq!(e.cur(1).buf.line_of(e.point(1)), 4);
    keys(&mut e, "M-, C-s");
    typing(&mut e, 1, "https");
    keys(&mut e, "RET C-c C-o");
    assert_eq!(echo(&e), "OPEN https://example.com/b");
    // 文書でないバッファの URL（直後でもよい）
    std::fs::write(t.path("d.rs"), "// http://x.y/z\n").unwrap();
    e.find_file(1, &t.path("d.rs"), false);
    keys(&mut e, "C-e");
    mx(&mut e, "browse-url-at-point");
    assert_eq!(echo(&e), "OPEN http://x.y/z");
    // LaTeX の参照
    let mut e = link_ed(&t, "a.tex", "\\section{A}\\label{s:a}\n\nx\n\n\\section{B}\n\nsee \\ref{s:a}\n");
    keys(&mut e, "TAB RET");
    assert_eq!(e.cur(1).buf.line_of(e.point(1)), 0);
    // Scheme から
    assert_eq!(eval(&mut e, "(map link-url (links (current-buffer)))"), "(\"#s:a\")");
    assert!(eval(&mut e, r#"(browse-url "file:///etc/hosts")"#).contains("http、https、mailto のリンクだけ"));
}

#[test]
fn preview_は_asciidoc_と_latex_も出し_言語ごとのコマンドはほかの言語を断る() {
    // AsciiDoc を M-x preview で
    let mut e = ed("= 題\n\n*太字* の段落\n");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.adoc"));
    e.resize(1, 80, 20);
    mx(&mut e, "latex-preview");
    assert!(echo(&e).contains("LaTeX のバッファではない"), "{}", echo(&e));
    // キーは markdown-mode と同じ
    keys(&mut e, "C-c C-c p");
    assert_eq!(preview_text(&e), "  題\n  ══\n\n  太字 の段落\n");
    // 打てば描き直す
    keys(&mut e, "M->");
    typing(&mut e, 1, "続き\n");
    let now = std::time::Instant::now();
    e.preview_tick(now);
    e.preview_tick(now + std::time::Duration::from_secs(1));
    assert_eq!(preview_text(&e), "  題\n  ══\n\n  太字 の段落続き\n", "同じ段落の続き");
    // LaTeX を M-x latex-preview で
    let mut e = ed("\\section{節}\n本文\n");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.tex"));
    e.resize(1, 80, 20);
    mx(&mut e, "asciidoc-preview");
    assert!(echo(&e).contains("AsciiDoc のバッファではない"), "{}", echo(&e));
    mx(&mut e, "latex-preview");
    assert_eq!(preview_text(&e), "  節\n  ──\n\n  本文\n");
    // 文書でなければ断る
    let mut e = ed("x\n");
    mx(&mut e, "preview");
    assert!(echo(&e).contains("Markdown、AsciiDoc、LaTeX、Org のどれか"), "{}", echo(&e));
}

#[test]
fn markdown_preview_の分ける向きは設定で変えられ_markdown_でなければ断る() {
    let mut e = ed_md("x\n");
    e.global.markdown_preview_split = "below".into();
    mx(&mut e, "markdown-preview");
    assert!(matches!(e.views[&1].wins.layout, super::window::Layout::Split { side: false, .. }), "下に分ける");
    // auto: 端末の画面が縦長なら下に、横長なら右に（セルの大きさが分からなければ、縦が横の 2 倍とみなす）
    let side = |cols, rows, cell| {
        let mut e = ed_md("x\n");
        e.global.markdown_preview_split = "auto".into();
        e.resize(1, cols, rows);
        e.views.get_mut(&1).unwrap().term.image.cell = cell;
        mx(&mut e, "markdown-preview");
        let super::window::Layout::Split { side, .. } = e.views[&1].wins.layout else { panic!("分ける") };
        side
    };
    assert!(side(120, 40, (0, 0)) && side(80, 40, (0, 0)));
    assert!(!side(80, 60, (0, 0)) && !side(79, 40, (0, 0)));
    assert!(side(80, 60, (10, 13)) && !side(80, 40, (8, 20)), "セルの大きさが分かれば、それで比べる");
    let mut e = ed("x\n");
    mx(&mut e, "markdown-preview");
    assert!(echo(&e).contains("Markdown のバッファではない"), "{}", echo(&e));
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
}

#[test]
fn 元の文書を閉じたら_プレビューも閉じるか尋ねる() {
    let open = || {
        let mut e = ed_md("# Title\n");
        mx(&mut e, "preview");
        let p = preview_win(&e).0;
        (e, p)
    };
    // y なら、プレビューのために分けたウィンドウごと閉じる
    let (mut e, p) = open();
    keys(&mut e, "C-x k RET");
    assert!(e.buffer_by_name("t").is_none(), "元は、答える前に閉じている");
    assert!(screen(&mut e).last().unwrap().starts_with("*Preview: t* も閉じる？"), "{:?}", screen(&mut e));
    keys(&mut e, "y");
    assert!(!e.bufs.contains_key(&p));
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
    // n と C-g なら残る
    for k in ["n", "C-g"] {
        let (mut e, p) = open();
        keys(&mut e, "C-x k RET");
        keys(&mut e, k);
        assert!(e.bufs.contains_key(&p), "{k}");
        assert!(e.views[&1].mini.is_none(), "{k}");
        assert_eq!(e.views[&1].wins.layout.leaves().len(), 2, "{k}");
    }
    // ウィンドウごと閉じるとき（C-x 4 0）も
    let (mut e, p) = open();
    keys(&mut e, "C-x 4 0");
    assert!(e.buffer_by_name("t").is_none());
    keys(&mut e, "y");
    assert!(!e.bufs.contains_key(&p));
    assert_eq!(e.views[&1].wins.layout.leaves().len(), 1);
    // 未保存の変更があれば、それを先に尋ねる
    let t = Tmp::new("kill-preview");
    std::fs::write(t.path("a.md"), "# A\n").unwrap();
    let mut e = ed("");
    e.resize(1, 80, 20);
    e.find_file(1, &t.path("a.md"), false);
    mx(&mut e, "preview");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x k RET");
    assert!(e.buffer_by_name("a.md").is_some());
    keys(&mut e, "y");
    assert!(e.buffer_by_name("a.md").is_none());
    assert!(e.buffer_by_name("*Preview: a.md*").is_some());
    keys(&mut e, "y");
    assert!(e.buffer_by_name("*Preview: a.md*").is_none());
    // プレビューの方を閉じるときは、尋ねない
    let (mut e, p) = open();
    keys(&mut e, "C-x o C-x k RET");
    assert!(!e.bufs.contains_key(&p) && e.views[&1].mini.is_none());
    assert!(e.buffer_by_name("t").is_some());
}

#[test]
fn markdown_preview_は元のポイントに追従し_切り替えられる() {
    let md: String = (0..40).map(|i| format!("## H{i}\n\npara {i}\n\n")).collect();
    let mut e = ed_md(&md);
    mx(&mut e, "markdown-preview");
    assert_eq!(preview_top(&mut e), 0);
    // 元の末尾へ。プレビューも、末尾の段落が同じ高さに来るようにスクロールする
    keys(&mut e, "M->");
    e.preview_tick(std::time::Instant::now());
    let top = preview_top(&mut e);
    assert!(top > 100, "{top}");
    let (p, w) = preview_win(&e);
    let line = e.in_window(1, w, |ed, id| ed.cur(id).buf.line_of(ed.point(id)));
    assert_eq!(e.bufs[&p].buf.line(line).trim(), "para 39");
    // 切ると、元のポイントを動かしても、そのまま
    mx(&mut e, "markdown-preview-toggle-follow");
    assert_eq!(echo(&e), "プレビューの追従: 切");
    keys(&mut e, "M-<");
    e.preview_tick(std::time::Instant::now());
    assert_eq!(preview_top(&mut e), top);
    mx(&mut e, "markdown-preview-toggle-follow");
    assert_eq!(echo(&e), "プレビューの追従: 入");
    assert_eq!(preview_top(&mut e), 0);
    e.ext_start_now(vec![]);
    // プレビューの RET で、元のその所へ
    keys(&mut e, "C-x o");
    // H0、下線、空、para 0、空、H1、下線、空、para 1
    for _ in 0..8 {
        keys(&mut e, "n");
    }
    assert_eq!(e.cur(1).buf.line(e.cur(1).buf.line_of(e.point(1))).trim(), "para 1");
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "t");
    assert_eq!(e.point(1), md.find("para 1").unwrap());
}

#[test]
fn markdown_preview_の表はウィンドウの幅に合わせる() {
    let mut e = ed_md("| a | b |\n|---|---|\n| 1 | 2 |\n");
    mx(&mut e, "markdown-preview");
    // 表の行の幅（左の余白を含む）と、プレビューの中身の幅（折り返しの印の 1 桁を除く）から右の余白
    // （本文の 2 桁と、表の 2 桁）を除いた幅
    let widths = |e: &mut Editor| {
        let first = preview_text(e).lines().next().unwrap().to_string();
        let (_, w) = preview_win(e);
        let cols = e.in_window(1, w, |ed, id| ed.cols(id));
        (render::width_of(&first, render::Metrics::default()), cols - 1 - 4)
    };
    let (got, want) = widths(&mut e);
    assert_eq!(got, want, "{}", preview_text(&e));
    assert!(got < 40, "左右に分けた右の幅: {got}");
    // 端末を広げると、表も広がる
    e.resize(1, 120, 20);
    e.preview_tick(std::time::Instant::now());
    let (got2, want) = widths(&mut e);
    assert_eq!(got2, want, "{}", preview_text(&e));
    assert!(got2 > got);
    // 上下に分けると、端末の幅いっぱい
    mx(&mut e, "markdown-preview-toggle-split");
    let (got3, want) = widths(&mut e);
    assert_eq!((got3, want), (115, 115), "{}", preview_text(&e));
    // 余白の設定を変えると、すぐに描き直す
    e.global.markdown_preview_margin = 0;
    e.global.markdown_preview_table_margin = 5;
    e.preview_tick(std::time::Instant::now());
    assert!(preview_text(&e).starts_with("     ┌"), "{}", preview_text(&e));
}

#[test]
fn markdown_preview_のコードブロックは文法の色() {
    let mut e = ed_md("text\n\n```rust\nfn main() {}\n```\n");
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    mx(&mut e, "markdown-preview");
    keys(&mut e, "C-x o C-x 1");
    assert_eq!(text(&e), "  text\n\n    fn main() {}\n");
    assert_eq!(faces_now(&mut e, 2), [("fn".to_string(), face::KEYWORD), ("main".into(), face::FUNCTION)]);
    // 文法の無い言語は定数の色
    let mut e = ed_md("```nosuchlang\nabc\n```\n");
    mx(&mut e, "markdown-preview");
    keys(&mut e, "C-x o C-x 1");
    assert_eq!(faces_now(&mut e, 0), [("abc".to_string(), face::CONSTANT)]);
}

// ---------------------------------------------------------------------------
// キーボードマクロ（C-x (、C-x )、C-x e）
// ---------------------------------------------------------------------------

#[test]
fn キーボードマクロを記録して動かし_e_で繰り返す() {
    let mut e = ed("");
    keys(&mut e, "C-x ( a b C-x )");
    assert_eq!(text(&e), "ab");
    assert!(echo(&e).contains("記録した（2 キー"), "{}", echo(&e));
    keys(&mut e, "C-x e");
    assert_eq!(text(&e), "abab");
    // 続けて e で、また動かす。ほかのキーを押すと、e はふつうの文字
    keys(&mut e, "e e C-f e");
    assert_eq!(text(&e), "ababababe");
    // 数引数は回数
    keys(&mut e, "C-u 2 C-x e");
    assert_eq!(text(&e), "ababababeabab");
    // 記録の途中の C-x e は、終えてから動かす
    keys(&mut e, "C-x ( x C-x e");
    assert!(text(&e).ends_with("xx"), "{}", text(&e));
    // C-g で記録をやめる（前のマクロのまま）
    keys(&mut e, "C-x ( y C-g C-x e");
    assert!(text(&e).ends_with("xxyx"), "{}", text(&e));
}

#[test]
fn キーボードマクロは検索が見つからなければ止まる() {
    let mut e = ed("a-b-c-d\n");
    // - を探して消すことを、エラーになるまで繰り返す
    keys(&mut e, "C-x ( C-s - RET DEL C-x )");
    assert_eq!(text(&e), "ab-c-d\n");
    keys(&mut e, "C-u 0 C-x e");
    assert_eq!(text(&e), "abcd\n");
    // M-x で記録を終えても、M-x の分は記録しない
    let mut e = ed("");
    keys(&mut e, "C-x ( z");
    mx(&mut e, "kmacro-end-macro");
    assert_eq!(e.kmacro_last_spec().as_deref(), Some("z"));
}

#[test]
fn 拡張からキーボードマクロを読み書きして動かす() {
    let (mut e, _t) = ext_ed("", r#"(define-command! "my-macro" "" (lambda () (execute-kbd-macro "h i SPC" 2)))"#);
    mx(&mut e, "my-macro");
    assert_eq!(text(&e), "hi hi ");
    assert_eq!(eval(&mut e, r#"(set-last-kbd-macro! "C-a o k")"#), "");
    keys(&mut e, "C-x e");
    assert_eq!(text(&e), "okhi hi ");
    assert_eq!(eval(&mut e, "(last-kbd-macro)"), "C-a o k");
}

// ---------------------------------------------------------------------------
// 矩形編集（同梱の syake/rect）
// ---------------------------------------------------------------------------

#[test]
fn 矩形を消して貼り_空白にし_置き換える() {
    let (mut e, _t) = ext_ed("abcde\nfghij\nkl\nmnopq\n", "");
    // b から 4 行目の d の前まで（桁 1〜3）
    keys(&mut e, "C-f C-SPC C-n C-n C-n C-f C-f C-x r k");
    assert_eq!(text(&e), "ade\nfij\nk\nmpq\n", "{}", echo(&e));
    assert_eq!(lc(&e), (0, 1), "左上の角へ");
    // 覚えた矩形は、短い行の分を空白で埋める。kill ring にも入る
    assert_eq!(eval(&mut e, "(require \"syake/rect\") (length (killed-rectangle))"), "4");
    keys(&mut e, "M-> C-y");
    assert!(text(&e).ends_with("mpq\nbc\ngh\nl \nno"), "{:?}", text(&e));
    // 貼る: ポイントを左上の角にして、行ごとに入れる
    let (mut e, _t) = ext_ed("12345\n12345\n", "");
    keys(&mut e, "C-f C-SPC C-n C-f C-f C-x r M-w");
    assert_eq!(text(&e), "12345\n12345\n", "M-w は消さない");
    keys(&mut e, "M-< C-e C-x r y");
    assert_eq!(text(&e), "1234523\n1234523\n");
    // 空白にする、開く、置き換える、番号を付ける
    let (mut e, _t) = ext_ed("abcd\nefgh\n", "");
    keys(&mut e, "C-f C-SPC C-n C-f C-f C-x r c");
    assert_eq!(text(&e), "a  d\ne  h\n");
    keys(&mut e, "C-SPC C-n C-f C-x r o");
    assert_eq!(text(&e), "a   d\ne   h\n");
    keys(&mut e, "M-< C-f C-SPC C-n C-f C-f C-f C-x r t");
    typing(&mut e, 1, "XY");
    keys(&mut e, "RET");
    assert_eq!(text(&e), "aXYd\neXYh\n");
    keys(&mut e, "M-< C-SPC C-n C-x r N");
    assert_eq!(text(&e), "1 aXYd\n2 eXYh\n");
}

#[test]
fn 矩形の桁は全角とタブの幅で数える() {
    let (mut e, _t) = ext_ed("あいう\nabcdef\n", "");
    // 1 行目の「い」の前（桁 2）から、2 行目の桁 5 まで（右の端をまたぐ「う」も消す。emacs と同じ）
    keys(&mut e, "C-f C-SPC C-n C-f C-f C-f C-x r d");
    assert_eq!(text(&e), "あ\nabf\n");
    let (mut e, _t) = ext_ed("\tx\nabcdefghij\n", "");
    assert_eq!(eval(&mut e, "(column-at 1)"), "8");
    assert_eq!(eval(&mut e, "(pos-at-column 2 3)"), "6");
    assert_eq!(eval(&mut e, "(pos-at-column 1 4)"), "1", "タブが桁 4 をまたぐので、次の文字");
}

#[test]
fn キーボードマクロに名前を付けてコマンドにする() {
    let (mut e, _t) = ext_ed("", "");
    keys(&mut e, "C-x ( a \" C-x )");
    keys(&mut e, "C-x C-k n");
    typing(&mut e, 1, "my-quote");
    keys(&mut e, "RET");
    assert!(echo(&e).contains("M-x my-quote で動かせる"), "{}", echo(&e));
    mx(&mut e, "my-quote");
    assert_eq!(text(&e), "a\"a\"");
    // init.scm に書く形（kill ring にも入れた）
    keys(&mut e, "C-y");
    assert!(
        text(&e).ends_with(
            "(define-command! \"my-quote\" \"キーボードマクロ: a \\\"\"\n  (lambda () (execute-kbd-macro \"a \\\"\" (or (prefix-arg) 1))))\n"
        ),
        "{}",
        text(&e)
    );
}

// ---------------------------------------------------------------------------
// 一致の数（isearch-lazy-count）と、ほかのウィンドウのスクロール（C-M-v）
// ---------------------------------------------------------------------------

#[test]
fn インクリメンタルサーチのプロンプトに一致の数を出す() {
    let mut e = ed("foo bar foo baz foo\n");
    keys(&mut e, "C-s f o o");
    assert!(echo_line(&mut e).starts_with("1/3 I-search: foo"), "{}", echo_line(&mut e));
    keys(&mut e, "C-s C-s");
    assert!(echo_line(&mut e).starts_with("3/3 I-search: foo"), "{}", echo_line(&mut e));
    keys(&mut e, "x");
    assert!(echo_line(&mut e).starts_with("0/0 Failing I-search: foox"), "{}", echo_line(&mut e));
    keys(&mut e, "C-g C-g");
    // 設定で切れる
    e.global.search_lazy_count = false;
    keys(&mut e, "M-> C-r b a");
    assert!(echo_line(&mut e).starts_with("I-search backward: ba"), "{}", echo_line(&mut e));
}

#[test]
fn ほかのウィンドウをスクロールする() {
    let long: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let mut e = ed(&long);
    e.resize(1, 40, 20);
    assert!(keys_err(&mut e, "C-M-v").contains("ほかのウィンドウが無い"));
    keys(&mut e, "C-x 2 C-M-v");
    let other = |e: &mut Editor| {
        let w = *e.views[&1].wins.others.keys().next().unwrap();
        e.in_window(1, w, |ed, id| ed.views[&id].top.line)
    };
    let top = other(&mut e);
    assert!(top > 0, "{top}");
    assert_eq!(e.views[&1].top.line, 0, "選んでいるウィンドウは動かさない");
    keys(&mut e, "M-<prior>");
    assert_eq!(other(&mut e), 0);
    // 数引数は行数
    keys(&mut e, "C-u 3 C-M-v");
    assert_eq!(other(&mut e), 3);
}

fn keys_err(e: &mut Editor, spec: &str) -> String {
    keys(e, spec);
    echo(e)
}

#[test]
fn 矩形の選択を画面に見せ_その間のキーは矩形に効く() {
    let (mut e, _t) = ext_ed("abcdef\nab\nabcdef\n", "");
    e.resize(1, 40, 8);
    // 1 行目の b から C-x SPC、3 行目の桁 4 まで（2 行目は短いが、上下に動いた桁を保つ）
    keys(&mut e, "C-f C-x SPC C-n C-n C-f C-f C-f");
    assert!(e.cur(1).rect_mark);
    let styled = |e: &mut Editor, row: usize| -> Vec<(String, u8)> {
        let (rows, _) = e.render(1).unwrap();
        rows[row].iter().filter(|s| s.style == style::REGION).map(|s| (s.text.clone(), s.style)).collect()
    };
    assert_eq!(styled(&mut e, 0), [("bcd".to_string(), style::REGION)]);
    // 短い行は、行の後ろまで色を伸ばす
    assert_eq!(styled(&mut e, 1), [("b".to_string(), style::REGION), ("  ".to_string(), style::REGION)]);
    assert_eq!(styled(&mut e, 2), [("bcd".to_string(), style::REGION)]);
    // C-w で矩形を kill し、選択を解く
    keys(&mut e, "C-w");
    assert_eq!(text(&e), "aef\na\naef\n");
    assert!(!e.cur(1).mark_active && !e.cur(1).rect_mark);
    assert_eq!(styled(&mut e, 0), []);
    // ふつうの C-SPC は矩形にしない。C-x SPC をもう一度で、ふつうのリージョンに戻す
    keys(&mut e, "M-< C-SPC C-f C-x SPC C-x SPC");
    assert!(e.cur(1).mark_active && !e.cur(1).rect_mark);
    // M-w で覚えて C-x r y で貼る
    keys(&mut e, "C-g M-< C-x SPC C-n C-f M-w");
    assert!(!e.cur(1).mark_active);
    keys(&mut e, "M-< C-e C-x r y");
    // 短い 2 行目は、桁 3 まで空白で埋めてから貼る（emacs と同じ）
    assert_eq!(text(&e), "aefa\na  a\naef\n");
}

// ---------------------------------------------------------------------------
// migemo（ローマ字で日本語を探す）
// ---------------------------------------------------------------------------

#[test]
fn migemo_の関数で検索の文字列を正規表現にする() {
    // kaki の頭までを打つ間も、同じ正規表現にする（本物の migemo も、打ちかけのローマ字を変える）
    let scm = r#"(set-isearch-migemo-function!
                   (lambda (s) (if (member s '("k" "ka" "kak" "kaki")) "(kaki|かき|柿)" #f)))"#;
    let (mut e, _t) = ext_ed("柿の木\nかきくけこ\nkaki\nx\n", scm);
    e.resize(1, 60, 10);
    e.global.search_migemo = true;
    keys(&mut e, "C-s k a k i");
    assert_eq!(e.point(1), "柿".len());
    assert!(echo_line(&mut e).starts_with("1/3 Migemo I-search: kaki"), "{}", echo_line(&mut e));
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), "柿の木\nかき".len());
    // M-m でやめると、文字列のまま探す
    keys(&mut e, "M-m");
    assert_eq!(e.point(1), "柿の木\nかきくけこ\nkaki".len());
    assert!(echo_line(&mut e).starts_with("1/1 I-search: kaki"), "{}", echo_line(&mut e));
    keys(&mut e, "RET");
    // 関数が #f を返せば、文字列のまま
    keys(&mut e, "M-< C-s x");
    assert!(echo_line(&mut e).starts_with("1/1 Migemo I-search: x"), "{}", echo_line(&mut e));
    assert_eq!(e.point(1), "柿の木\nかきくけこ\nkaki\nx".len());
    keys(&mut e, "C-g C-g");
    // 正規表現で探すときは使わない
    keys(&mut e, "C-M-s k a k i");
    assert!(echo_line(&mut e).starts_with("1/1 Regexp I-search: kaki"), "{}", echo_line(&mut e));
}

#[test]
fn 設定によらず_m_x_で_migemo_の検索を始める() {
    let scm = r#"(set-isearch-migemo-function!
                   (lambda (s) (if (member s '("k" "ka" "kak" "kaki")) "(kaki|かき|柿)" #f)))"#;
    let (mut e, _t) = ext_ed("kaki\n柿の木\n", scm);
    e.resize(1, 60, 10);
    assert!(!e.global.search_migemo);
    // 設定が false なら、ふつうの C-s は文字列で探す
    keys(&mut e, "C-s k a k i");
    assert!(echo_line(&mut e).starts_with("1/1 I-search: kaki"), "{}", echo_line(&mut e));
    keys(&mut e, "RET M->");
    mx(&mut e, "isearch-backward-migemo");
    keys(&mut e, "k a k i");
    assert!(echo_line(&mut e).starts_with("2/2 Migemo I-search backward: kaki"), "{}", echo_line(&mut e));
    assert_eq!(e.point(1), "kaki\n".len());
    keys(&mut e, "RET M-<");
    mx(&mut e, "isearch-forward-migemo");
    keys(&mut e, "k a k i C-s");
    assert_eq!(e.point(1), "kaki\n柿".len());
}

#[cfg(unix)]
#[test]
fn migemo_は_cmigemo_を動かしたままにして問い合わせる() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new("migemo-fake");
    // cmigemo の代わり（kaki だけを変える。起動した回数を数える）
    let script = t.path("fake-cmigemo");
    let count = t.path("started");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho x >> '{}'\nwhile IFS= read -r l; do case \"$l\" in kaki) echo '(kaki|かき|柿)';; *) echo \"$l\";; esac; done\n",
            count.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(t.path("dict"), "").unwrap();
    let scm = format!(
        "(require \"syake/migemo\")\n(migemo-set-command! \"{}\")\n(migemo-set-dictionary! \"{}\")\n",
        script.display(),
        t.path("dict").display()
    );
    let (mut e, _t) = ext_ed("柿(x\nかき(\n", &scm);
    e.resize(1, 60, 10);
    e.global.search_migemo = true;
    // 記号は逃がしてつなぐ（kaki だけを cmigemo に渡す）
    keys(&mut e, "C-s k a k i (");
    assert_eq!(e.point(1), "柿(".len(), "{}", echo(&e));
    keys(&mut e, "C-s");
    assert_eq!(e.point(1), "柿(x\nかき(".len());
    keys(&mut e, "RET C-s k a k i RET");
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1, "起動は 1 回だけ");
}

#[test]
fn migemo_が使えなければ文字列で探す() {
    let scm = "(require \"syake/migemo\")\n(migemo-set-command! \"no-such-cmigemo-for-syake-test\")\n";
    let (mut e, _t) = ext_ed("abc kaki\n", scm);
    e.resize(1, 60, 10);
    e.global.search_migemo = true;
    keys(&mut e, "C-s k");
    assert!(echo(&e).contains("migemo をやめた") && echo(&e).contains("見つからない"), "{}", echo(&e));
    keys(&mut e, "a k i");
    assert_eq!(e.point(1), "abc kaki".len());
    assert!(echo_line(&mut e).starts_with("1/1 I-search: kaki"), "{}", echo_line(&mut e));
}

/// 本物の cmigemo（PATH に無ければ確かめない）
#[test]
fn migemo_本物の_cmigemo_で日本語を探す() {
    if crate::lsp::which("cmigemo").is_none() {
        eprintln!("cmigemo が無いので確かめない");
        return;
    }
    let (mut e, _t) = ext_ed("これは日本語の文章です。\nカキと柿(かき)\n", "");
    e.resize(1, 60, 10);
    e.global.search_migemo = true;
    keys(&mut e, "C-s n i h o n g o");
    assert_eq!(e.point(1), "これは日本語".len(), "{}", echo(&e));
    keys(&mut e, "C-g C-g M-< C-s k a k i");
    assert_eq!(e.point(1), "これは日本語の文章です。\nカキ".len(), "{}", echo(&e));
    // 記号を混ぜても正規表現が壊れない
    keys(&mut e, "C-g C-g M-< C-s k a k i (");
    assert_eq!(e.point(1), "これは日本語の文章です。\nカキと柿(".len(), "{}", echo(&e));
    for s in ["C-g C-g M-< C-s [ k a | ?", "C-g C-g M-< C-s k a k i )"] {
        keys(&mut e, s);
        assert!(!echo(&e).contains("migemo をやめた"), "{}", echo(&e));
    }
}

// ---------------------------------------------------------------------------
// ファイラーを C-g で閉じる（yazi の中と、syake の側）
// ---------------------------------------------------------------------------

#[test]
fn yazi_には_c_g_を足した設定のフォルダを渡す() {
    let (mut e, t) = ext_ed("x\n", "");
    e.filer_jobs.record();
    e.test_yazi_config = Some(t.path("yazi-config"));
    assert!(e.global.filer_yazi_ctrl_g, "既定で足す");
    // 端末を明け渡す形: クライアントに環境変数を渡す
    keys(&mut e, "C-x d");
    let req = e.filer_requests.pop().expect("クライアントに頼む").1;
    let (k, dir) = &req.env[0];
    assert_eq!(k, "YAZI_CONFIG_HOME");
    let keymap = std::fs::read_to_string(std::path::Path::new(dir).join("keymap.toml")).unwrap();
    assert!(keymap.contains("<C-g>") && keymap.contains("quit"), "{keymap}");
    e.filer_done(1, vec![], None);
    // 端末のペイン: コマンドを syake exec-env で包む（どの端末でも同じように渡せる）
    in_terminal(&mut e, &[("TERM_PROGRAM", "WezTerm"), ("WEZTERM_PANE", "3")]);
    keys(&mut e, "C-x d");
    let req = e.filer_jobs.recorded().pop().unwrap().1;
    let i = req.command.iter().position(|a| a == "exec-env").expect("包む");
    assert_eq!(req.command[i + 1], format!("YAZI_CONFIG_HOME={dir}"));
    assert_eq!(req.command[i + 2], "--");
    assert_eq!(req.command[i + 3], "yazi");
    e.filer_done(1, vec![], None);
    // yazi でなければ足さない
    e.global.filer_program = "my-filer".into();
    in_terminal(&mut e, &[]);
    keys(&mut e, "C-x d");
    assert!(e.filer_requests.pop().unwrap().1.env.is_empty());
}

#[cfg(unix)]
#[test]
fn syake_の側の_c_g_でファイラーを閉じる() {
    let t = Tmp::new("filer-cancel");
    let marker = t.path("closed");
    let scm = format!(
        "(set-filer-launcher! (lambda (p s c d) (filer-run '(\"sleep\" \"30\") '(\"touch\" \"{}\"))))",
        marker.display()
    );
    let (mut e, _t) = ext_ed("x\n", &scm);
    keys(&mut e, "C-x d");
    assert!(e.views[&1].filer_pending.is_some());
    let t0 = std::time::Instant::now();
    keys(&mut e, "C-g");
    assert!(echo(&e).contains("ファイラーを閉じる"), "{}", echo(&e));
    while e.views[&1].filer_pending.is_some() {
        assert!(t0.elapsed() < std::time::Duration::from_secs(10), "閉じない");
        std::thread::sleep(std::time::Duration::from_millis(20));
        e.poll_filer();
    }
    assert!(marker.exists(), "閉じるコマンドを動かした");
    assert!(echo(&e).contains("選ばなかった"), "{}", echo(&e));
    // 動かしていなければ、C-g はふつうの Quit
    keys(&mut e, "C-g");
    assert!(!echo(&e).contains("ファイラー"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// キーボードマクロのカウンタ、リング、編集（同梱の syake/kmacro）
// ---------------------------------------------------------------------------

#[test]
fn キーボードマクロのカウンタを入れて足す() {
    let (mut e, _t) = ext_ed("", "");
    // 記録の間にも入れる（0）。動かすたびに 1 ずつ足す
    keys(&mut e, "C-x ( C-x C-k C-i RET C-x )");
    keys(&mut e, "C-u 3 C-x e");
    assert_eq!(text(&e), "0\n1\n2\n3\n", "{}", echo(&e));
    // 記録の前に書式を決めると、次の記録から使う。C-u 8 C-x ( なら 8 から
    keys(&mut e, "C-x C-k C-f");
    typing(&mut e, 1, "[%03d]");
    keys(&mut e, "RET C-u 8 C-x ( C-x C-k C-i C-x ) C-x e e");
    assert!(text(&e).ends_with("[008][009][010]"), "{:?} {}", text(&e), echo(&e));
    // 数引数で足す数を決め、C-x C-k C-c で値を決める
    keys(&mut e, "C-u 1 0 0 C-x C-k C-c C-u 5 C-x C-k C-i C-x C-k C-i");
    assert!(text(&e).ends_with("[100][105]"), "{:?}", text(&e));
    keys(&mut e, "C-x C-k C-a");
    typing(&mut e, 1, "-200");
    keys(&mut e, "RET C-x C-k C-i");
    assert!(text(&e).ends_with("[-94]"), "{:?}", text(&e));
}

#[test]
fn キーボードマクロのリングを回す() {
    let (mut e, _t) = ext_ed("", "");
    keys(&mut e, "C-x ( a C-x ) C-x ( b C-x ) C-x ( c C-x )");
    assert_eq!(text(&e), "abc");
    keys(&mut e, "C-x C-k C-v");
    assert!(echo(&e).contains("マクロ: c") && echo(&e).contains("ほか 2 個"), "{}", echo(&e));
    // 次へ回すと、1 つ前に記録したもの
    keys(&mut e, "C-x C-k C-n C-x e");
    assert!(text(&e).ends_with('b'), "{:?}", text(&e));
    keys(&mut e, "C-x C-k C-n C-x e");
    assert!(text(&e).ends_with('a'), "{:?}", text(&e));
    // 前へ戻す
    keys(&mut e, "C-x C-k C-p C-x e");
    assert!(text(&e).ends_with('b'), "{:?}", text(&e));
    // 入れ替え、消す
    keys(&mut e, "C-x C-k C-t C-x e");
    assert!(text(&e).ends_with('a'), "{:?}", text(&e));
    keys(&mut e, "C-x C-k C-d C-x C-k C-d C-x C-k C-d");
    keys(&mut e, "C-x C-k C-v");
    assert!(echo(&e).contains("マクロが無い"), "{}", echo(&e));
    keys(&mut e, "C-x C-k C-n");
    assert!(echo(&e).contains("無い"), "{}", echo(&e));
}

#[test]
fn キーボードマクロを直す() {
    let (mut e, _t) = ext_ed("x\n", "");
    keys(&mut e, "C-x ( C-a a C-x )");
    keys(&mut e, "C-x C-k e");
    assert!(text(&e).starts_with(";; キーボードマクロを直す"), "{:?}", text(&e));
    assert!(text(&e).ends_with("C-a a\n"), "{:?}", text(&e));
    // 本文を書き換えて C-c C-c
    keys(&mut e, "C-k");
    typing(&mut e, 1, "C-e b");
    keys(&mut e, "C-c C-c");
    assert!(echo(&e).contains("マクロを直した: C-e b"), "{}", echo(&e));
    assert_eq!(text(&e), "ax\n", "元のバッファに戻る");
    keys(&mut e, "C-x e");
    assert_eq!(text(&e), "axb\n");
    // 読めないキーなら決めずにとどまる。C-c C-k でやめる
    keys(&mut e, "C-x C-k e C-k");
    typing(&mut e, 1, "C-zz");
    keys(&mut e, "C-c C-c");
    assert!(echo(&e).contains("キーの表記が不正"), "{}", echo(&e));
    assert!(text(&e).starts_with(";;"));
    keys(&mut e, "C-c C-k");
    assert_eq!(text(&e), "axb\n");
    keys(&mut e, "C-x C-k C-v");
    assert!(echo(&e).contains("マクロ: C-e b"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// キーバインドの一覧（syake/keyhelp。§5-21）と、アイコン（§5-20）
// ---------------------------------------------------------------------------

/// 一覧の、見出しの後の行（列の間の空白は 1 つにまとめる）
fn keyhelp_rows(e: &Editor) -> Vec<String> {
    let b = e.buffer_by_name("*Key Bindings*").expect("一覧がある");
    let t = e.bufs[&b].buf.text();
    t.lines().skip(1).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

const HELP_MODE: &str = r#"
(define-command! "my-find" "わたしの C-x C-f" (lambda () #t))
(define-command! "my-x" "わたしの C-t" (lambda () #t))
(define-mode! "my-mode" "My" '(("C-x C-f" "my-find") ("C-t" "my-x") ("C-c a b" "my-x")))
"#;

#[test]
fn キーの割り当てを_先に引く表から_効くかどうかと一緒に集める() {
    let (mut e, _t) = ext_ed("abc\n", HELP_MODE);
    eval(&mut e, "(set-buffer-mode! (current-buffer) \"my-mode\")");
    let b = e.views[&1].buf;
    // 全体の表に、モードの表が隠すもの: 同じキーと、途中がコマンドになったもの
    e.keymap.set(&keymap::parse_keys("C-t x").unwrap(), Some(keymap::Bound::from_name("undo"))).unwrap_err();
    let rows = e.key_bindings(b);
    let find = |k: &str, ctx: &str| rows.iter().find(|r| r.0 == k && r.2 == ctx).cloned();
    assert_eq!(rows[0].2, "my-mode", "先に引く表から");
    assert_eq!(find("C-x C-f", "my-mode"), Some(("C-x C-f".into(), "my-find".into(), "my-mode".into(), true)));
    assert_eq!(find("C-x C-f", "global").map(|r| (r.1, r.3)), Some(("find-file".into(), false)), "隠される");
    assert_eq!(find("C-x C-s", "global").map(|r| r.3), Some(true), "C-x の続きは、全体の表も引く");
    assert_eq!(find("C-c a b", "my-mode").map(|r| r.3), Some(true));
    // 引いた結果と食い違わない
    let maps = e.active_keymaps(b);
    for (k, cmd, _, active) in &rows {
        let name = match super::lookup_in(&maps, &keymap::parse_keys(k).unwrap()).1 {
            keymap::Lookup::Command(c) => c.name().to_string(),
            keymap::Lookup::Ext(n) => n.to_string(),
            _ => String::new(),
        };
        assert!(!active || name == *cmd, "{k}: {cmd} と {name}");
    }
}

#[test]
fn describe_bindings_は一覧を出し_打つたびに絞り込む() {
    let (mut e, _t) = ext_ed("abc\n", HELP_MODE);
    e.resize(1, 100, 30);
    eval(&mut e, "(set-buffer-mode! (current-buffer) \"my-mode\")");
    mx(&mut e, "describe-binding");
    assert_eq!(e.cur(1).name, "*Key Bindings*", "{}", echo(&e));
    let all = keyhelp_rows(&e);
    assert!(all.len() > 150, "{}", all.len());
    assert_eq!(all[0], "C-c a b my-x my-mode");
    assert!(all.contains(&"C-x C-f my-find my-mode".to_string()));
    assert!(all.contains(&"C-x C-f find-file global shadowed".to_string()));
    let head = |e: &Editor| e.cur(1).buf.line(0).trim_end().to_string();
    assert!(head(&e).starts_with("Key ") && head(&e).ends_with("State"), "{}", head(&e));
    assert!(mode_line(&mut e).contains("(KeyHelp:All)"), "{}", mode_line(&mut e));
    assert_eq!(lc(&e).0, 1, "最初の行に置く");
    // 打つたびに減る。空白で区切らず、打ったとおりに探す
    keys(&mut e, "/");
    typing(&mut e, 1, "c-x c-f");
    let rows = keyhelp_rows(&e);
    assert_eq!(rows, ["C-x C-f my-find my-mode", "C-x C-f find-file global shadowed"]);
    assert!(mode_line(&mut e).contains(&format!("(KeyHelp:All [c-x c-f 2/{}])", all.len())), "{}", mode_line(&mut e));
    // 列を変える（All → Key → Command）
    keys(&mut e, "TAB TAB");
    assert_eq!(keyhelp_rows(&e), Vec::<String>::new());
    assert!(mode_line(&mut e).contains("KeyHelp:Command"), "{}", mode_line(&mut e));
    // C-g で元に戻す
    keys(&mut e, "C-g");
    assert_eq!(keyhelp_rows(&e), all);
    assert!(mode_line(&mut e).contains("(KeyHelp:All)"), "{}", mode_line(&mut e));
    // ^ と $、大文字は区別する。RET で残す
    keys(&mut e, "C-s TAB");
    typing(&mut e, 1, "^C-x C-f$");
    keys(&mut e, "RET");
    assert_eq!(keyhelp_rows(&e).len(), 2);
    // 隠されたキーを出さない
    keys(&mut e, "t");
    assert_eq!(keyhelp_rows(&e), ["C-x C-f my-find my-mode"]);
    keys(&mut e, "t");
    // 説明とコピー
    keys(&mut e, "M-< n RET");
    assert_eq!(echo(&e), "C-x C-f は my-find: わたしの C-x C-f");
    keys(&mut e, "n RET");
    assert!(echo(&e).starts_with("C-x C-f は find-file: ") && echo(&e).ends_with("効かない）"), "{}", echo(&e));
    keys(&mut e, "w");
    assert_eq!(e.kill_ring[0], "C-x C-f");
    // 絞り込みをやめ、全体のキーを除く
    keys(&mut e, "DEL L");
    assert_eq!(keyhelp_rows(&e), ["C-c a b my-x my-mode", "C-t my-x my-mode", "C-x C-f my-find my-mode"]);
    assert!(mode_line(&mut e).contains("[local]"), "{}", mode_line(&mut e));
    // Command の列で並べ替える（逆順、元の順）
    keys(&mut e, "M-< n");
    for _ in 0..12 {
        keys(&mut e, "C-f");
    }
    keys(&mut e, "S");
    assert_eq!(keyhelp_rows(&e)[0], "C-x C-f my-find my-mode");
    assert!(head(&e).contains("Command v"), "{}", head(&e));
    keys(&mut e, "S");
    assert_eq!(keyhelp_rows(&e)[2], "C-x C-f my-find my-mode");
    keys(&mut e, "S");
    assert_eq!(keyhelp_rows(&e)[0], "C-c a b my-x my-mode");
    // q で閉じる
    keys(&mut e, "q");
    assert_eq!((e.cur(1).name.as_str(), e.views[&1].wins.layout.leaves().len()), ("t", 1));
    // C-h b と C-u
    keys(&mut e, "C-u C-h b");
    assert_eq!(keyhelp_rows(&e).len(), 3);
}

#[test]
fn バッファの一覧は_名前が日本語でも最後まで描く() {
    let (mut e, t) = ext_ed("abc\n", "");
    for f in ["日本語.txt", "a.txt"] {
        std::fs::write(t.path(f), "").unwrap();
        keys(&mut e, "C-x C-f C-a C-k");
        typing(&mut e, 1, &t.path(f).display().to_string());
        keys(&mut e, "RET");
    }
    for nerd in [false, true] {
        e.views.get_mut(&1).unwrap().settings.nerd_font_available = nerd;
        keys(&mut e, "C-x C-b");
        let s = text(&e);
        assert!(!echo(&e).contains("境界"), "{}", echo(&e));
        assert!(["日本語.txt", "a.txt", "*scratch*"].iter().filter(|n| s.contains(*n)).count() >= 2, "{s}");
        assert!(s.lines().any(|l| l.contains("日本語.txt") && l.contains(" 0 ")), "{s}");
        keys(&mut e, "q");
    }
}

#[test]
fn バッファの一覧のパスは_ホームを短くして区切りを設定に合わせる() {
    let (mut e, _t) = ext_ed("abc\n", "");
    e.resize(1, 200, 24);
    // 無いファイルなので、ディスクには何も書かない
    let home = std::env::home_dir().unwrap().display().to_string();
    let mut paths = vec![format!("{home}/no-such-dir/a.txt"), format!("{home}2/b.txt")];
    let mut want = vec!["~/no-such-dir/a.txt".to_string(), format!("{home}2/b.txt")];
    if cfg!(windows) {
        // 打ったままの / と、大文字と小文字のちがい
        paths[0] = paths[0].replace('\\', "/");
        paths.push(format!(r"{}\no-such-dir\c.txt", home.to_lowercase()));
        want.push("~/no-such-dir/c.txt".into());
    }
    for p in &paths {
        e.find_file(1, Path::new(p), false);
    }
    for sep in ["/", "\\"] {
        e.global.path_separator = sep.into();
        keys(&mut e, "C-x C-b");
        let s = text(&e);
        for w in &want {
            // macOS と Linux では、設定によらず /
            let w = if cfg!(windows) { w.replace(['/', '\\'], sep) } else { w.clone() };
            assert!(s.lines().any(|l| l.ends_with(&format!(" {w}"))), "{w}:\n{s}");
        }
        keys(&mut e, "q");
    }
    assert_eq!(eval(&mut e, r#"(abbreviate-file-name (expand-file-name "~"))"#), "~");
}

/// 行の、アイコン（私用領域の文字）と、その色
fn icons_in(row: &Row) -> Vec<(char, Option<Rgb>)> {
    let private = |c: &char| ('\u{E000}'..='\u{F8FF}').contains(c) || *c >= '\u{F0000}';
    row.iter()
        .flat_map(|s| s.text.chars().filter(private).map(|c| (c, s.attr.and_then(|a| a.fg))).collect::<Vec<_>>())
        .collect()
}

#[test]
fn nerd_font_があれば候補とバッファの一覧にアイコンを出す() {
    let (mut e, t) = ext_ed("abc\n", "");
    e.resize(1, 80, 24);
    std::fs::create_dir(t.path("d")).unwrap();
    std::fs::create_dir(t.path("d/src")).unwrap();
    for f in ["d/a.rs", "d/b.unknown", "d/日本語.md"] {
        std::fs::write(t.path(f), "x\n").unwrap();
    }
    let dir = format!("{}/", t.path("d").display());
    let row_of = |e: &mut Editor, s: &str| {
        let f = e.render(1);
        let has = |r: &Row| r.iter().map(|s| s.text.as_str()).collect::<String>().contains(s);
        f.unwrap().0.into_iter().find(|r| has(r)).unwrap_or_else(|| panic!("{s} の行が無い"))
    };
    let open = |e: &mut Editor| {
        keys(e, "C-x C-f C-a C-k");
        typing(e, 1, &dir);
    };
    // 既定では出さない
    open(&mut e);
    assert_eq!(icons_in(&row_of(&mut e, "a.rs")), []);
    keys(&mut e, "C-g");
    e.views.get_mut(&1).unwrap().settings.nerd_font_available = true;
    open(&mut e);
    let rs = icons_in(&row_of(&mut e, "a.rs"));
    assert_eq!(rs, [('\u{e7a8}', Some(Rgb::Rgb(0xb0, 0x70, 0x4a)))]);
    let src = icons_in(&row_of(&mut e, "src/"));
    assert_eq!(src.len(), 1);
    assert_ne!(src, rs);
    assert_eq!(icons_in(&row_of(&mut e, "b.unknown")).len(), 1);
    // 幅が曖昧な文字を 2 桁にする端末でも、アイコンは 1 桁
    let m = render::Metrics { tab: 8, cjk: true };
    assert_eq!((render::width_of("\u{e7a8}", m), render::width_of("○", m)), (1, 2));
    keys(&mut e, "C-g");
    // バッファの一覧: ファイルはその種類、ほかはモード。色も付ける
    open(&mut e);
    typing(&mut e, 1, "a.rs");
    keys(&mut e, "RET");
    keys(&mut e, "C-x C-b");
    assert!(text(&e).lines().next().unwrap().starts_with(" CRM   Buffer"), "{}", text(&e));
    assert_eq!(icons_in(&row_of(&mut e, "a.rs ")), rs);
    // C-x b: 候補の行に出し、入力の行には出さない
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "a.r");
    assert_eq!(icons_in(&row_of(&mut e, "1/1")), []);
    let rows = e.render(1).unwrap().0;
    let prompt = rows.iter().position(|r| r.iter().any(|s| s.text.contains("Switch to buffer"))).unwrap();
    assert_eq!(icons_in(&rows[prompt + 1]), rs);
    keys(&mut e, "C-g");
    // カテゴリのアイコン（M-x）
    keys(&mut e, "M-x");
    typing(&mut e, 1, "find-file-other");
    assert_eq!(icons_in(&row_of(&mut e, "find-file-other-window ")).len(), 1);
}

#[test]
fn ミニバッファの入力が変わったら_minibuffer_change_のフックを動かす() {
    let (mut e, _t) = ext_ed(
        "abc\n",
        r#"
(define seen '())
(add-hook! 'minibuffer-change (lambda (c s) (set! seen (cons (string-append c ":" s) seen))))
(define-command! "ask" "" (lambda () (read-string "? " (lambda (s) #t) '(initial . "q") '(category . "my"))))
"#,
    );
    mx(&mut e, "ask");
    typing(&mut e, 1, "ab");
    keys(&mut e, "C-b DEL RET");
    let s = eval(&mut e, "(filter (lambda (x) (starts-with? x \"my:\")) (reverse seen))");
    assert_eq!(s, "(\"my:qa\" \"my:qab\" \"my:qb\")", "ポイントだけ動かしたときと、始めの入力では動かさない");
}

// ---------------------------------------------------------------------------
// CSV / TSV（§5-22）
// ---------------------------------------------------------------------------

/// CSV のファイル `name` を開いた状態（60 桁 × 10 行）
fn csv_ed(name: &str, text: &str) -> (Editor, Tmp) {
    let (mut e, t) = ext_ed("", "");
    e.resize(1, 60, 10);
    let p = t.path(name);
    std::fs::write(&p, text).unwrap();
    keys(&mut e, "C-x C-f C-a C-k");
    typing(&mut e, 1, &p.display().to_string());
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, name);
    e.global.gutter_git = false;
    (e, t)
}

/// 本文の行（見出しを含み、モードラインとエコー領域を除く）
fn csv_rows(e: &mut Editor, n: usize) -> Vec<String> {
    screen_trim(e).into_iter().take(n).collect()
}

fn cursor(e: &mut Editor) -> (u16, u16) {
    e.render(1).unwrap().1
}

#[test]
fn csv_の列をそろえて見せ_中身は変えない() {
    let src = "id,name,qty\n1,\"りんご, 赤\",10\n200,b,3\n";
    let (mut e, _t) = csv_ed("a.csv", src);
    assert_eq!(
        csv_rows(&mut e, 5),
        [
            "id  │ name         │ qty",
            "id  │ name         │ qty",
            "1   │ \"りんご, 赤\" │ 10",
            "200 │ b            │ 3",
            "",
        ],
        "上の 1 行は固定の見出し"
    );
    assert_eq!(text(&e), src);
    assert!(!e.cur(1).buf.is_modified());
    // カーソルとポイントの桁、上下の移動は、そろえた桁で（id の列から name の列へ）
    assert_eq!(cursor(&mut e), (0, 1));
    keys(&mut e, "TAB");
    assert_eq!((lc(&e), cursor(&mut e)), ((0, 3), (6, 1)));
    keys(&mut e, "C-n C-n");
    assert_eq!((lc(&e), cursor(&mut e)), ((2, 4), (6, 3)));
    // 打てば、列の幅も変わる
    typing(&mut e, 1, "xxxxxxxxxxxxxxx");
    assert_eq!(csv_rows(&mut e, 4)[2], "1   │ \"りんご, 赤\"     │ 10");
    assert!(text(&e).ends_with("200,xxxxxxxxxxxxxxxb,3\n"));
    assert!(mode_line(&mut e).contains("(CSV F2)"), "{}", mode_line(&mut e));
}

#[test]
fn csv_の項目を_tab_で移る() {
    let (mut e, _t) = csv_ed("a.tsv", "ab\tc\nd\te");
    keys(&mut e, "C-f TAB");
    assert_eq!(lc(&e), (0, 3));
    keys(&mut e, "TAB");
    assert_eq!(lc(&e), (1, 0), "行の終わりなら次の行");
    keys(&mut e, "TAB TAB");
    assert_eq!((lc(&e), echo(&e).contains("最後の項目")), ((1, 2), true), "{}", echo(&e));
    keys(&mut e, "C-e S-TAB");
    assert_eq!(lc(&e), (1, 2), "途中なら、その項目の始め");
    keys(&mut e, "S-TAB S-TAB");
    assert_eq!(lc(&e), (0, 3));
    keys(&mut e, "C-u 2 TAB");
    assert_eq!(lc(&e), (1, 2));
    assert_eq!(text(&e), "ab\tc\nd\te");
}

#[test]
fn csv_の長い項目を切り_ポイントが入ったら見せる() {
    let (mut e, _t) = csv_ed("a.csv", "k,abcdefghijklmn,yyy,z\nk,b,yyy,z\n");
    e.global.csv_max_width = 8;
    e.global.csv_header_line = false;
    mx(&mut e, "csv-header-line");
    assert_eq!(csv_rows(&mut e, 2), ["k │ abcdefg… │ yyy │ z", "k │ b        │ yyy │ z"]);
    // 見えている所では切ったまま。隠れた所に入ったら、その行だけ全部見せる
    keys(&mut e, "TAB");
    assert_eq!(csv_rows(&mut e, 1), ["k │ abcdefg… │ yyy │ z"]);
    keys(&mut e, "C-u 9 C-f");
    assert_eq!(csv_rows(&mut e, 2), ["k │ abcdefghijklmn │ yyy │ z", "k │ b        │ yyy │ z"]);
    assert_eq!(cursor(&mut e), (13, 0));
    keys(&mut e, "TAB");
    assert_eq!((csv_rows(&mut e, 1)[0].as_str(), cursor(&mut e)), ("k │ abcdefg… │ yyy │ z", (15, 0)));
}

#[test]
fn csv_は折り返さずに横へスクロールする() {
    let cell = "x".repeat(18);
    let row = |n: usize| format!("{n}{cell},{n}{cell},{n}{cell},{n}{cell}");
    let (mut e, _t) = csv_ed("a.csv", &format!("a,b,c,d\n{}\n{}\n", row(1), row(2)));
    let first = csv_rows(&mut e, 4);
    assert!(first[2].starts_with("1xxx") && first[2].ends_with('$'), "{first:?}");
    assert_eq!(first[2].chars().count(), 60);
    // 右の列へ移ると、見出しも一緒にずれる
    keys(&mut e, "TAB TAB TAB");
    let s = csv_rows(&mut e, 4);
    let (x, y) = cursor(&mut e);
    assert_eq!((y, s[0].chars().nth(x as usize), s[1].chars().nth(x as usize)), (1, Some('d'), Some('d')), "{s:?}");
    assert!(s[2].starts_with('$') && s[2].chars().nth(x as usize) == Some('1'), "{s:?}");
    // マウスで指した所も、ずれた桁で数える
    click(&mut e, syake_protocol::msg::MouseKind::Down, x, 3);
    assert_eq!(e.cur(1).buf.slice(e.point(1)..e.point(1) + 2), "2x");
    assert_eq!(lc(&e).0, 2);
    // 先頭へ戻る
    keys(&mut e, "C-a");
    assert_eq!(csv_rows(&mut e, 4), first);
}

#[test]
fn csv_の見出しは縦にスクロールしても残る() {
    let body: String = (1..=30).map(|i| format!("{i},v{i}\n")).collect();
    let (mut e, _t) = csv_ed("a.csv", &format!("no,val\n{body}"));
    keys(&mut e, "M->");
    let s = csv_rows(&mut e, 8);
    assert_eq!(s[0], "no │ val");
    let (_, y) = cursor(&mut e);
    assert!((1..8).contains(&y) && s.contains(&"30 │ v30".to_string()), "{s:?}");
    // 切り替え
    mx(&mut e, "csv-header-line");
    assert_ne!(csv_rows(&mut e, 1)[0], "no │ val");
    mx(&mut e, "csv-align-mode");
    keys(&mut e, "M-<");
    assert_eq!(csv_rows(&mut e, 2), ["no,val", "1,v1"]);
}

#[test]
fn csv_の区切りを推測し_変えられる() {
    let (mut e, _t) = csv_ed("a.csv", "a;b,c\naaa;b\n");
    assert_eq!(csv_rows(&mut e, 3)[1..], ["a;b │ c", "aaa;b"], "同じ数なら , を使う");
    mx(&mut e, "csv-set-separator");
    typing(&mut e, 1, ";\n");
    assert_eq!(echo(&e), "区切り: ;");
    assert_eq!(csv_rows(&mut e, 3)[1..], ["a   │ b,c", "aaa │ b"]);
    // ほかの名前のファイルでも使える
    let (mut e, _t) = csv_ed("a.txt", "a|b\nccc|d\n");
    assert_eq!(csv_rows(&mut e, 1), ["a|b"]);
    mx(&mut e, "csv-align-mode");
    assert_eq!(csv_rows(&mut e, 3)[1..], ["a   │ b", "ccc │ d"]);
}

#[test]
fn csv_の引用符の中の改行と_矩形() {
    let (mut e, _t) = csv_ed("a.csv", "a,b,c\n1,\"x\ny,y\",2\nlong,z,3\n");
    assert_eq!(csv_rows(&mut e, 5)[1..], ["a    │ b    │ c", "1    │ \"x", "y,y\"        │ 2", "long │ z    │ 3"]);
    // 矩形は、そろえた桁で選ぶ（2 列目を消す）
    let (mut e, _t) = csv_ed("b.csv", "a,bbb,c\nlong,z,3\n");
    keys(&mut e, "TAB C-x SPC C-n TAB C-w");
    assert_eq!(text(&e), "a,c\nlong,3\n");
}

#[test]
fn 大きな_csv_は打つたびに見直さず_画面の行で列を広げる() {
    let line = "1234567890,ab,xyz\n";
    let (mut e, _t) = csv_ed("a.csv", &line.repeat((300 << 10) / line.len()));
    assert_eq!(csv_rows(&mut e, 2)[1], "1234567890 │ ab │ xyz");
    keys(&mut e, "TAB");
    typing(&mut e, 1, "cd");
    assert_eq!(csv_rows(&mut e, 3)[1..], ["1234567890 │ cdab │ xyz", "1234567890 │ ab   │ xyz"]);
    // 狭めるのは、そろえ直したとき
    keys(&mut e, "DEL DEL");
    assert_eq!(csv_rows(&mut e, 2)[1], "1234567890 │ ab   │ xyz");
    mx(&mut e, "csv-align-mode");
    mx(&mut e, "csv-align-mode");
    assert_eq!(csv_rows(&mut e, 2)[1], "1234567890 │ ab │ xyz");
}

// ---------------------------------------------------------------------------
// 翻訳（syake/ai、syake/plamo、syake/deepl、syake/translate。§5-12）
// ---------------------------------------------------------------------------

/// 受け取った要求（1 行目とヘッダー、本文）
type Got = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

/// 偽の HTTP のサーバー。`f`（要求の 1 行目とヘッダー、本文）→（状態、本文）。受け取った要求を溜める
fn fake_http(f: impl Fn(&str, &str) -> (u16, String) + Send + 'static) -> (u16, Got) {
    use std::io::{BufRead, BufReader, Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Got::default();
    let g = got.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut head, mut len) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let (status, reply) = f(&head, &body);
            g.lock().unwrap().push((head, body));
            let _ =
                write!(s, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    (port, got)
}

/// 偽の llama-server（原文を取り出し、`tr` で「訳す」）
fn fake_llama(tr: impl Fn(&str) -> String + Send + 'static) -> (u16, Got) {
    fake_http(move |head, body| {
        if head.starts_with("GET /health ") {
            return (200, r#"{"status":"ok"}"#.into());
        }
        if head.starts_with("GET /props ") {
            return (200, r#"{"model_path":"/m/plamo-3-translate-0.8b-Q4_K_M.gguf"}"#.into());
        }
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let p = v["prompt"].as_str().unwrap();
        let p = p.split("<|plamo:tag|>input").nth(1).unwrap().split("<|plamo:msg|>").nth(1).unwrap();
        let src = p.split("<|plamo:tag|>").next().unwrap();
        (200, serde_json::json!({ "content": tr(src), "stop_type": "eos" }).to_string())
    })
}

fn tr_scm(port: u16) -> String {
    format!(
        "(require \"syake/translate\")\n(require \"syake/plamo\")\n(plamo-set! 'profiles '((fast \"0.8b\" {port} \"偽\")))\n(plamo-set! 'command \"/no/such/llama-server\")\n(plamo-set! 'model-dir \"/no/such/models\")\n"
    )
}

#[test]
fn 段落を訳して別のバッファに出す() {
    let (port, got) = fake_llama(|s| if s.contains("`gone`") { "消えた".into() } else { format!("訳「{s}」") });
    let text0 = "First line\nof one.\n\nUse `gone` here.\n\nThird.\n";
    let (mut e, _t) = ext_ed(text0, &tr_scm(port));
    e.resize(1, 100, 40);
    let src = e.views[&1].buf;
    // ポイントのある段落だけ
    keys(&mut e, "M-< C-c T t");
    let out = |e: &Editor| e.buffer_by_name("*translation*").map(|b| e.bufs[&b].buf.text()).unwrap_or_default();
    ext_wait_for(&mut e, "段落", |e| echo(e).contains("段落の翻訳が終わった（1 件）"));
    assert!(out(&e).contains("First line of one.\n\n訳「First line of one.」\n"), "{}", out(&e));
    assert!(!out(&e).contains("Third"), "{}", out(&e));
    assert_eq!(e.views[&1].buf, src, "選ぶウィンドウは変えない");
    assert_eq!(e.window_ids(1).len(), 2);
    // リージョンなら、その中の段落をすべて。消えたコードを知らせる
    keys(&mut e, "C-x h C-c T t");
    ext_wait_for(&mut e, "リージョン", |e| echo(e).contains("段落の翻訳が終わった（3 件）"));
    let o = out(&e);
    assert_eq!(o.matches("訳「").count(), 2, "前の結果は消す: {o}");
    assert!(o.contains("消えた\n（原文にあって訳文に無い: `gone`）"), "{o}");
    assert_eq!(text(&e), text0, "元のバッファは変えない");
    let got = got.lock().unwrap();
    let posts: Vec<serde_json::Value> = got
        .iter()
        .filter(|(h, _)| h.starts_with("POST /completion "))
        .map(|(_, b)| serde_json::from_str(b).unwrap())
        .collect();
    assert_eq!(
        posts[0]["prompt"],
        "<|plamo:tag|>dataset<|plamo:msg|>translation<|plamo:tag|>input<|plamo:msg|>First line of one.<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>ja<|plamo:key|>form<|plamo:val|>plain<|plamo:msg|>"
    );
    assert_eq!(posts[0]["n_predict"], 64);
    assert_eq!(posts[0]["stop"][0], "<|plamo:tag|>");
    assert!(
        posts[3]["prompt"]
            .as_str()
            .unwrap()
            .contains("<|plamo:tag|>context<|plamo:msg|>Use `gone` here.<|plamo:tag|>input"),
        "前の段落を文脈に渡す: {}",
        posts[3]["prompt"]
    );
}

#[test]
fn 翻訳を始められないときは理由を知らせる() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let (mut e, _t) = ext_ed("Hello world\n", &tr_scm(port));
    keys(&mut e, "C-c T t");
    ext_wait_for(&mut e, "起動", |e| echo(e).contains("PLaMo（手元）: "));
    assert!(echo(&e).contains("/no/such/models に、名前に 0.8b を含む .gguf が無い"), "{}", echo(&e));
    assert!(e.buffer_by_name("*translation*").is_none());
    // 起動しても落ちるサーバーは、出力を添えて知らせる
    #[cfg(unix)]
    {
        let t = Tmp::new("fake-models");
        std::fs::write(t.path("x-0.8b-y.gguf"), "").unwrap();
        let sh = t.path("llama-server");
        std::fs::write(&sh, "#!/bin/sh\necho \"boom $3\"\nexit 1\n").unwrap();
        std::fs::set_permissions(&sh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        eval(&mut e, &format!("(plamo-set! 'command \"{}\")", sh.display()));
        eval(&mut e, &format!("(plamo-set! 'model-dir \"{}\")", t.path("").display()));
        keys(&mut e, "C-c T t");
        ext_wait_for(&mut e, "落ちる", |e| echo(e).contains("翻訳サーバーが落ちた: boom --host"));
    }
    // 違うモデルが動いているポート
    let (port, _) = fake_http(|h, _| {
        (200, if h.starts_with("GET /props ") { r#"{"model_path":"/m/other.gguf"}"# } else { "{}" }.into())
    });
    eval(&mut e, &format!("(plamo-set! 'profiles '((fast \"0.8b\" {port} \"偽\")))"));
    keys(&mut e, "C-c T t");
    ext_wait_for(&mut e, "別のモデル", |e| echo(e).contains("別のモデルを動かしている（/m/other.gguf）"));
}

#[test]
fn コメントを訳して下に出す() {
    let (port, got) = fake_llama(|s| format!("訳{}", s.len()));
    let t = Tmp::new("translate-comments");
    let (mut e, _t) = ext_ed("", &tr_scm(port));
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    e.global.gutter_git = false;
    e.resize(1, 60, 20);
    let src = "// The first comment line\n// continues here.\n//\n// Another paragraph here.\nfn f() {\n    /* An indented block comment */\n    g(\"// not a comment\"); // もう日本語のコメント\n}\n// TODO\n";
    let p = t.path("a.rs");
    std::fs::write(&p, src).unwrap();
    e.find_file(1, &p, false);
    while !e.cur(1).syntax.as_ref().is_some_and(|s| s.is_ready()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.poll_syntax();
    }
    keys(&mut e, "C-c T c");
    ext_wait_for(&mut e, "コメント", |e| echo(e).contains("コメントの翻訳が終わった（3 件"));
    let rows = screen_trim(&mut e);
    assert_eq!(
        &rows[..9],
        [
            "// The first comment line",
            "// continues here.",
            "▸ 訳38",
            "//",
            "// Another paragraph here.",
            "▸ 訳23",
            "fn f() {",
            "    /* An indented block comment */",
            "    ▸ 訳25",
        ],
        "{rows:?}"
    );
    assert_eq!(text(&e), src, "中身は変えない");
    assert!(!e.cur(1).buf.is_modified());
    // C-n は注記を飛び越す
    keys(&mut e, "M-< C-n C-n");
    assert_eq!(cursor(&mut e), (0, 3));
    // 前に行を足しても、コメントに付いて動く。コメントを消せば、訳も消える
    keys(&mut e, "M-< RET");
    assert_eq!(screen_trim(&mut e)[3], "▸ 訳38");
    keys(&mut e, "C-n C-n C-n C-k");
    assert!(!screen_trim(&mut e).iter().any(|l| l == "▸ 訳23"), "{:?}", screen_trim(&mut e));
    // 訳し直しても増えない
    keys(&mut e, "C-c T c");
    ext_wait_for(&mut e, "もう一度", |e| echo(e).contains("コメントの翻訳が終わった（2 件"));
    assert_eq!(screen_trim(&mut e).iter().filter(|l| l.contains("▸")).count(), 2);
    keys(&mut e, "C-c T x");
    assert_eq!(echo(&e), "コメントの訳を 2 件消した");
    assert!(!screen_trim(&mut e).iter().any(|l| l.contains("▸")));
    assert!(e.cur(1).notes.is_none());
    let sent: Vec<String> = got.lock().unwrap().iter().map(|x| x.1.clone()).collect();
    assert!(!sent.iter().any(|b| b.contains("not a comment") || b.contains("日本語") || b.contains("TODO")));
}

#[test]
fn ドキュメントのコメントは_箇条書きを分け_コードの例を訳さない() {
    let (port, _) = fake_llama(|s| format!("訳({s})"));
    let t = Tmp::new("translate-doc-comments");
    let (mut e, _t) = ext_ed("", &tr_scm(port));
    e.highlighter.insert("rust", crate::syntax::tests::rust_grammar());
    e.global.gutter_git = false;
    e.resize(1, 60, 30);
    let p = t.path("a.rs");
    let src = "/// # Protocol list\n/// Intro sentence here\n/// * first item of list\n///   goes on here\n/// * second item of list\n///\n/// ```rust\n/// let code_example = 1;\n/// ```\n/// After the example.\nfn f() {}\n";
    std::fs::write(&p, src).unwrap();
    e.find_file(1, &p, false);
    while !e.cur(1).syntax.as_ref().is_some_and(|s| s.is_ready()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.poll_syntax();
    }
    keys(&mut e, "C-c T c");
    ext_wait_for(&mut e, "コメント", |e| echo(e).contains("コメントの翻訳が終わった"));
    let notes: Vec<String> = screen_trim(&mut e).into_iter().filter(|l| l.contains("▸")).collect();
    assert_eq!(
        notes,
        [
            "▸ 訳(# Protocol list)",
            "▸ 訳(Intro sentence here)",
            "▸ 訳(* first item of list goes on here)",
            "▸ 訳(* second item of list)",
            "▸ 訳(After the example.)",
        ]
    );
}

/// 100 桁の行（`0         1         2 …` と、10 桁ごとに番号）と、短い行
fn long_ed(cols: u16) -> (Editor, Tmp) {
    let long: String = (0..10).map(|i| format!("{i}123456789")).collect();
    let (mut e, t) = ext_ed(&format!("{long}\nshort\n{long}\n"), "");
    e.resize(1, cols, 8);
    keys(&mut e, "M-<");
    (e, t)
}

#[test]
fn 単語の切れ目で折り返す() {
    let (mut e, _t) = ext_ed("the quick brown fox jumps over\n日本語の文章をここに書いて、続けます。\n", "");
    e.resize(1, 21, 10);
    keys(&mut e, "M-<");
    assert_eq!(screen_trim(&mut e)[0], "the quick brown fox \\");
    mx(&mut e, "toggle-word-wrap");
    assert_eq!(echo(&e), "単語の切れ目で折り返す");
    let rows = screen_trim(&mut e);
    assert_eq!(
        &rows[..5],
        ["the quick brown fox", "jumps over", "日本語の文章をここに", "書いて、続けます。", ""],
        "{rows:?}"
    );
    // カーソルとクリックの位置も合う
    keys(&mut e, "C-u 2 0 C-f");
    assert_eq!(cursor(&mut e), (0, 1));
    clicks(&mut e, 1, 6, 1);
    assert_eq!(e.point(1), 26);
    mx(&mut e, "toggle-word-wrap");
    assert_eq!(echo(&e), "ウィンドウの右端で折り返す");
    keys(&mut e, "C-x x t");
    mx(&mut e, "toggle-word-wrap");
    assert!(echo(&e).contains("ここでは折り返していない"));
}

#[test]
fn 保存のときに行末の空白を消す() {
    let t = Tmp::new("trim");
    let dirty = "a  \n\t\nb\t c \nd　\n";
    let (mut e, p) = opened(&t, "a.txt", dirty);
    keys(&mut e, "C-x C-s");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), dirty, "変えていなければ触らない");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x C-s");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("x{dirty}"), "既定では消さない");
    set(&mut e, "files.trim_trailing_whitespace = true");
    typing(&mut e, 1, "y ");
    keys(&mut e, "C-e C-x C-s");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "xy a\n\nb\t c\nd　\n", "全角の空白は残す");
    assert_eq!((e.point(1), e.cur(1).buf.is_modified()), (4, false));
    // 1 回の undo で戻る
    keys(&mut e, "C-/");
    assert_eq!(text(&e), format!("xy {dirty}"));
    // .editorconfig が優先する
    std::fs::write(t.path(".editorconfig"), "root = true\n[*.md]\ntrim_trailing_whitespace = false\n").unwrap();
    let (mut e, p) = opened(&t, "b.md", "a  \n");
    set(&mut e, "files.trim_trailing_whitespace = true");
    typing(&mut e, 1, "x");
    keys(&mut e, "C-x C-s");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "xa  \n");
    // コマンド（リージョンの中だけ）
    let mut e = ed("a \nb \nc \n");
    keys(&mut e, "C-n C-SPC C-n");
    mx(&mut e, "delete-trailing-whitespace");
    assert_eq!((text(&e).as_str(), echo(&e).as_str()), ("a \nb\nc \n", "1 行の行末の空白を消した"));
}

#[test]
fn 折り返すかどうかを切り替える() {
    let (mut e, _t) = long_ed(40);
    assert!(screen_trim(&mut e)[0].ends_with('\\'), "始めは折り返す");
    keys(&mut e, "C-x x t");
    assert!(echo(&e).contains("長い行は端で切って見せる"), "{}", echo(&e));
    let rows = screen_trim(&mut e);
    assert_eq!(rows[0], "012345678911234567892123456789312345678$");
    assert_eq!((rows[1].as_str(), rows[2].len()), ("short", 40));
    // ポイントが見えるように、すべての行を横にずらす
    keys(&mut e, "C-e");
    let rows = screen_trim(&mut e);
    assert!(rows[0].starts_with('$') && rows[0].ends_with("9123456789"), "{rows:?}");
    assert_eq!(rows[1], "$");
    let (x, y) = cursor(&mut e);
    assert_eq!((x as usize, y), (rows[0].len(), 0));
    // 次の論理行へ。見える所へ戻る
    keys(&mut e, "C-n");
    assert_eq!(screen_trim(&mut e)[1], "short");
    assert_eq!(cursor(&mut e), (5, 1));
    // もう一度で折り返す。数引数で決めることもできる
    keys(&mut e, "C-x x t");
    assert!(echo(&e).contains("長い行は折り返して見せる"));
    assert!(screen_trim(&mut e)[0].ends_with('\\'));
    keys(&mut e, "C-u 1 C-x x t C-u 1 C-x x t");
    assert!(screen_trim(&mut e)[0].ends_with('$'));
    keys(&mut e, "C-u 0 C-x x t");
    assert!(screen_trim(&mut e)[0].ends_with('\\'));
    // 折り返していれば、横には送れない
    keys(&mut e, "C-x <");
    assert!(echo(&e).contains("ここでは長い行を折り返している"), "{}", echo(&e));
}

#[test]
fn 横に送る() {
    let (mut e, _t) = long_ed(40);
    keys(&mut e, "C-x x t C-u 1 0 C-x <");
    let rows = screen_trim(&mut e);
    assert_eq!(rows[0], "$123456789212345678931234567894123456789".chars().take(39).collect::<String>() + "$");
    // ポイントは見える所へ動く
    assert_eq!((e.point(1), cursor(&mut e)), (11, (1, 0)));
    keys(&mut e, "C-f");
    assert_eq!(eval(&mut e, "(window-hscroll (selected-window))"), "10", "見えていれば動かさない");
    // 右端より先へは送らない
    keys(&mut e, "C-x < C-x <");
    assert!(screen_trim(&mut e)[0].ends_with("9123456789"));
    keys(&mut e, "C-x <");
    assert!(echo(&e).contains("右にはもう無い"), "{}", echo(&e));
    keys(&mut e, "C-u 2 0 0 C-x >");
    assert!(screen_trim(&mut e)[0].starts_with("0123"));
    keys(&mut e, "C-x >");
    assert!(echo(&e).contains("左にはもう無い"));
    // 短い行にポイントがあっても、動くまでは送った所のまま
    keys(&mut e, "M-< C-n C-x <");
    assert!(screen_trim(&mut e)[0].starts_with("$9412"), "{:?}", screen_trim(&mut e));
    assert_eq!(cursor(&mut e), (0, 1));
    keys(&mut e, "C-b");
    assert!(screen_trim(&mut e)[0].starts_with("0123"));
    // 全角の文字の途中には置かない
    let (mut e, _t) = ext_ed(&"あ".repeat(60), "");
    e.resize(1, 40, 8);
    keys(&mut e, "M-< C-x x t C-u 1 0 C-x <");
    let h = eval(&mut e, "(window-hscroll (selected-window))");
    assert_eq!((h.as_str(), e.point(1) % 3, cursor(&mut e)), ("10", 0, (2, 0)));
}

#[test]
fn 分けたウィンドウだけ折り返さない() {
    let (mut e, _t) = long_ed(80);
    set(&mut e, "editor.truncate_lines = \"split\"");
    assert!(screen_trim(&mut e)[0].ends_with('\\'));
    keys(&mut e, "C-x 3");
    let rows = screen_trim(&mut e);
    assert_eq!(rows[0].matches('$').count(), 2, "{rows:?}");
    // 横のスクロールは、ウィンドウごと
    keys(&mut e, "C-e");
    let rows = screen_trim(&mut e);
    assert!(rows[0].starts_with('$') && rows[0].contains("|0123"), "{rows:?}");
    // 上下に分けただけなら折り返す
    keys(&mut e, "C-x 1 C-x 2 M-<");
    assert!(screen_trim(&mut e)[0].ends_with('\\'));
    // モードごとの設定
    set(&mut e, "[mode.rust.editor]\ntruncate_lines = true");
    let b = e.views[&1].buf;
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.rs"));
    e.forget_local(b);
    assert!(e.truncates(1));
    let err = eval(&mut e, r#"(set-buffer-setting! (current-buffer) "editor.truncate_lines" "x")"#);
    assert!(err.contains(r#"true、false、"split" のどれか"#), "{err}");
}

#[test]
fn 折り返さなくても差分と注記を出す() {
    let t = Tmp::new("truncate-overlay");
    let long = |c: &str| c.repeat(60);
    let (mut e, _) = opened(&t, "a.txt", &format!("{}\nb\n", long("x")));
    e.ext_start_now(vec![]);
    e.resize(1, 40, 10);
    keys(&mut e, "C-c C-d M-< C-k");
    typing(&mut e, 1, &long("y"));
    keys(&mut e, "C-x x t M-<");
    settle(&mut e);
    let rows = screen_trim(&mut e);
    assert_eq!(rows[0], format!("- {}$", "x".repeat(37)), "消した行も 1 行");
    assert_eq!(rows[1], format!("+ {}$", "y".repeat(37)));
    assert_eq!(cursor(&mut e), (2, 1));
    keys(&mut e, "C-u 5 C-x <");
    let rows = screen_trim(&mut e);
    assert!(rows[0].starts_with("- $x") && rows[1].starts_with("+ $y"), "一緒にずれる: {rows:?}");
    // 注記は折り返す
    let (mut e, _t) = long_ed(20);
    eval(&mut e, r#"(put-annotation! 0 4 "あいうえおかきくけこさし" 'dim 2)"#);
    keys(&mut e, "C-x x t");
    let rows = screen_trim(&mut e);
    assert_eq!(&rows[1..4], ["  あいうえおかきく", "  けこさし", "short"], "{rows:?}");
    keys(&mut e, "C-n");
    assert_eq!(cursor(&mut e), (0, 3));
}

#[test]
fn 続けて押すと語や行を選ぶ() {
    use syake_protocol::msg::MouseKind::*;
    let mut e = ed("foo_bar(baz, 日本語の本)  x\nline two\nline three\n");
    e.resize(1, 60, 10);
    let region = |e: &Editor| {
        let r = e.region(1).unwrap();
        assert!(e.cur(1).mark_active);
        e.cur(1).buf.slice(r)
    };
    for (n, x, want) in [
        (2, 1, "foo_bar"),
        (2, 7, "(baz, 日本語の本)"),
        (2, 8, "baz"),
        (2, 13, "日本語"),
        (2, 11, ","),
        (2, 25, "  "),
        (3, 1, "foo_bar(baz, 日本語の本)  x\n"),
    ] {
        clicks(&mut e, n, x, 0);
        assert_eq!(region(&e), want, "{n} 回、{x} 桁");
    }
    // 4 回目は 1 回目に戻る
    clicks(&mut e, 4, 1, 0);
    assert!(!e.cur(1).mark_active);
    // 押したまま引くと、その単位で伸ばす
    clicks(&mut e, 2, 1, 1);
    click(&mut e, Drag, 6, 1);
    assert_eq!((region(&e).as_str(), e.point(1) == e.region(1).unwrap().end), ("line two", true));
    click(&mut e, Drag, 9, 0);
    assert_eq!((region(&e).as_str(), lc(&e)), ("baz, 日本語の本)  x\nline", (0, 8)), "前へ引けば、始めの語も含める");
    clicks(&mut e, 3, 2, 1);
    click(&mut e, Drag, 2, 2);
    assert_eq!(region(&e), "line two\nline three\n");
    click(&mut e, Up, 2, 2);
    // 1 回だけなら、これまでどおり文字の単位
    clicks(&mut e, 1, 1, 1);
    click(&mut e, Drag, 6, 1);
    assert_eq!(region(&e), "ine t");
}

#[test]
fn ウィンドウの外まで引くと続けてスクロールする() {
    use syake_protocol::msg::MouseKind::*;
    let mut e = ed(&(0..100).map(|i| format!("line {i}\n")).collect::<String>());
    e.resize(1, 40, 12);
    let later = |e: &mut Editor, n: u32| {
        let mut now = std::time::Instant::now();
        for _ in 0..n {
            now += std::time::Duration::from_millis(100);
            if e.mouse_tick(now).is_none() {
                return false;
            }
        }
        true
    };
    clicks(&mut e, 1, 2, 3);
    click(&mut e, Drag, 4, 5);
    assert!(!later(&mut e, 1), "中にいる間は動かない");
    // 下へ（モードラインの上。10 行のウィンドウ）
    click(&mut e, Drag, 4, 10);
    assert!(later(&mut e, 5));
    let r = e.region(1).unwrap();
    assert_eq!((e.views[&1].top.line, r.start, lc(&e)), (5, 3 * 7 + 2, (14, 4)));
    assert!(e.cur(1).mark_active);
    // 上へ。端まで来たら止まる
    click(&mut e, Drag, 0, 0);
    assert!(!later(&mut e, 20));
    assert_eq!((e.views[&1].top.line, lc(&e)), (0, (0, 0)));
    // 離したら止める
    click(&mut e, Drag, 4, 11);
    assert!(later(&mut e, 1));
    click(&mut e, Up, 4, 11);
    assert!(!later(&mut e, 1));
}

#[test]
fn 一覧のダブルクリックは_ret_と同じ() {
    let t = Tmp::new("mouse-list");
    let mut e = link_ed(&t, "a.md", "# T\n\n[site](https://example.com/a) text\n");
    let r = e.views[&1].win_rect();
    let row = screen(&mut e).iter().position(|l| l.contains("  site text")).unwrap();
    clicks(&mut e, 1, r.x as u16 + 3, row as u16);
    assert_eq!(e.cur(1).name, "*Preview: a.md*");
    clicks(&mut e, 2, r.x as u16 + 3, row as u16);
    assert_eq!(echo(&e), "OPEN https://example.com/a");
}

#[test]
fn 中ボタンと修飾キーと割り当て() {
    use syake_protocol::msg::MouseKind::*;
    let (mut e, _t) = ext_ed(
        "one two\nsee https://example.com/x here\n",
        "(define-command! \"where\" \"\" (lambda () (message (number->string (point)))))",
    );
    e.resize(1, 60, 10);
    eval(&mut e, "(kill-new \"K\")");
    press(&mut e, Down, 1, (3, 0), "");
    assert_eq!((text(&e).lines().next().unwrap(), e.point(1)), ("oneK two", 4));
    // Alt でカーソルを足す
    press(&mut e, Down, 0, (0, 0), "M");
    assert_eq!((e.point(1), e.other_cursors(1)), (0, vec![(4, None)]));
    clicks(&mut e, 1, 2, 0);
    assert_eq!(e.cursor_count(1), 1, "ふつうのクリックで 1 つに戻る");
    // Ctrl でリンク
    eval(&mut e, r#"(set-browse-url-function! (lambda (url) (message (string-append "OPEN " url))))"#);
    press(&mut e, Down, 0, (8, 1), "C");
    assert_eq!((echo(&e).as_str(), lc(&e)), ("OPEN https://example.com/x", (1, 8)));
    press(&mut e, Down, 0, (1, 0), "C");
    assert_eq!(echo(&e), "ここにリンクは無い");
    // 割り当てを変える。mouse- で始まらないコマンドは、押した所へ移ってから
    let k = |s: &str| keymap::parse_keys(s).unwrap();
    e.keymap.set(&k("<C-mouse-1>"), Some(keymap::Bound::from_name("where"))).unwrap();
    e.keymap.set(&k("<mouse-2>"), None).unwrap();
    e.keymap.set(&k("<double-mouse-1>"), None).unwrap();
    press(&mut e, Down, 0, (5, 0), "C");
    assert_eq!(echo(&e), "5");
    let before = text(&e);
    press(&mut e, Down, 1, (3, 0), "");
    assert_eq!(text(&e), before);
    clicks(&mut e, 2, 2, 0);
    assert_eq!((e.point(1), e.cur(1).mark_active), (2, false), "無ければ、1 回の割り当て");
    mx(&mut e, "mouse-add-cursor");
    assert_eq!(echo(&e), "マウスで使うコマンド");
    // 名前の読み書き
    for s in ["<mouse-1>", "<C-M-double-mouse-3>", "<triple-mouse-2>", "<wheel-left>", "<C-wheel-up>"] {
        assert_eq!(keymap::keys_name(&k(s)), s);
    }
    for bad in ["<mouse-4>", "<mouse->", "<wheel-x>", "<quad-mouse-1>"] {
        assert!(keymap::parse_keys(bad).is_err(), "{bad}");
    }
}

#[test]
fn 右クリックのメニュー() {
    use syake_protocol::msg::MouseKind::*;
    let (mut e, _t) = ext_ed("one two\nthree\n", "");
    e.resize(1, 40, 12);
    press(&mut e, Down, 2, (5, 0), "");
    press(&mut e, Up, 2, (5, 0), "");
    let rows = screen_trim(&mut e);
    assert_eq!(
        &rows[..4],
        ["one two", "three 貼り付け       C-y", "      すべて選択   C-x h", "      元に戻す       C-/"],
        "{rows:?}"
    );
    // キーで選ぶ。ほかのキーと C-g で閉じる
    keys(&mut e, "n RET");
    assert_eq!((e.region(1).unwrap(), e.views[&1].menu.is_none()), (0..14, true));
    // 選んでいる範囲の中なら、範囲を残す。引いて離しても選べる
    clicks(&mut e, 2, 1, 0);
    press(&mut e, Down, 2, (1, 0), "");
    let rows = screen_trim(&mut e);
    assert!(rows[1].contains("切り取り") && rows[2].contains("コピー"), "{rows:?}");
    press(&mut e, Drag, 2, (4, 1), "");
    press(&mut e, Up, 2, (4, 1), "");
    assert_eq!(text(&e), " two\nthree\n");
    // 範囲の外なら、そこへ移る。外のクリックで閉じる
    clicks(&mut e, 2, 2, 0);
    press(&mut e, Down, 2, (0, 1), "");
    assert_eq!((e.cur(1).mark_active, lc(&e)), (false, (1, 0)));
    click(&mut e, Down, 39, 9);
    assert!(e.views[&1].menu.is_none());
    assert_eq!(lc(&e), (1, 0), "閉じるだけ");
    press(&mut e, Down, 2, (0, 0), "");
    e.keyboard_quit(1);
    assert!(e.views[&1].menu.is_none());
    // クリックで選ぶ。下の端では上に出す
    press(&mut e, Down, 2, (38, 9), "");
    press(&mut e, Up, 2, (38, 9), "");
    let rows = screen_trim(&mut e);
    let y = rows.iter().position(|l| l.contains("貼り付け")).unwrap();
    assert!(y < 9 && rows[y].trim_end().ends_with("C-y"), "{rows:?}");
    click(&mut e, Down, 30, y as u16);
    click(&mut e, Up, 30, y as u16);
    assert_eq!(text(&e), " two\nthree\none");
    // 中身を変える
    eval(&mut e, "(require \"syake/mouse\")");
    eval(&mut e, "(set-context-menu! (lambda () (append (context-menu-items) (list (list \"追加\" \"goto-line\")))))");
    mx(&mut e, "mouse-context-menu");
    assert!(screen_trim(&mut e).iter().any(|l| l.contains("追加")));
    keys(&mut e, "p RET");
    assert!(e.views[&1].mini.is_some());
}

#[test]
fn 候補をマウスで選ぶ_横に送る() {
    use syake_protocol::msg::{MouseKind::*, Wheel};
    let (mut e, _t) = ext_ed(&format!("{}\n", "0123456789".repeat(10)), "");
    e.resize(1, 40, 16);
    keys(&mut e, "M-x");
    typing(&mut e, 1, "toggle-truncate");
    let rows = screen_trim(&mut e);
    let y = rows.iter().rposition(|l| l.contains("toggle-truncate-lines")).unwrap();
    click(&mut e, Down, 3, y as u16);
    assert!(e.views[&1].mini.is_none() && e.truncates(1), "{}", echo(&e));
    let h = |e: &Editor| e.views[&1].hscroll;
    press(&mut e, Wheel(Wheel::Right), 0, (3, 0), "");
    assert_eq!(h(&e), 6);
    press(&mut e, Wheel(Wheel::Left), 0, (3, 0), "");
    assert_eq!(h(&e), 0);
    // ホイールで候補を送る
    keys(&mut e, "M-x");
    let sel = |e: &Editor| e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap().sel;
    let s0 = sel(&e).unwrap_or(0);
    screen(&mut e);
    press(&mut e, Wheel(Wheel::Down), 0, (3, 14), "");
    assert_eq!(sel(&e), Some(s0 + 3));
}

/// `|` の所にポイントを置いて、`k` を打った後（`|` がポイント）
fn press_at(e: &mut Editor, text: &str, k: &str) -> String {
    let p = text.find('|').expect("位置の印がある");
    let len = e.cur(1).buf.len_bytes();
    e.cur_mut(1).buf.edit(0..len, &text.replacen('|', "", 1));
    e.set_point(1, p);
    e.cur_mut(1).mark_active = false;
    e.cur_mut(1).buf.undo_boundary();
    keys(e, k);
    let (mut t, p) = (e.cur(1).buf.text(), e.point(1));
    t.insert(p, '|');
    t
}

/// 言語 `name` の空のバッファ（拡張つき）
fn lang_ed(name: &str) -> (Editor, Tmp) {
    let (mut e, t) = ext_ed("", "");
    e.cur_mut(1).lang = crate::syntax::detect(Path::new(name));
    let b = e.views[&1].buf;
    e.forget_local(b);
    (e, t)
}

#[test]
fn 括弧に入れる_出す() {
    let (mut e, _t) = lang_ed("a.rs");
    for (k, from, to) in [
        ("C-x j s", "f(a|), b", "f(a|, b)"),
        ("C-M-<right>", "f(a|), b.c(d)?; e", "f(a|, b.c(d)?); e"),
        ("C-u 2 C-x j s", "[|a] b c", "[|a b c]"),
        ("C-x j s", "f(|) a", "f(|a)"),
        ("C-x j s", "f(|), a", "f(|a)"),
        ("C-x j s", "g(f(a|)) b", "g(f(a|) b)"),
        ("C-x j s", "(\"x|\") b", "(\"x|\" b)"),
        ("C-x j s", "(a|)b", "(a| b)"),
        ("C-x j b", "f(a|, b)", "f(a|), b"),
        ("C-M-<left>", "f(a, b.c(1)|)", "f(a), b.c(1)|"),
        ("C-x j b", "f(|a)", "f(|) a"),
        ("C-x j S", "a (b|)", "(a b|)"),
        ("C-x j S", "a (|)", "(a|)"),
        ("C-x j B", "(a b|)", "a (b|)"),
        ("C-x j B", "(a|)", "a| ()"),
    ] {
        assert_eq!(press_at(&mut e, from, k), to, "{k}: {from}");
    }
    let (mut l, _t2) = lang_ed("a.scm");
    assert_eq!(press_at(&mut l, "(f |a) '(b c) d", "C-x j s"), "(f |a '(b c)) d");
    assert_eq!(press_at(&mut l, "(f a ,b|)", "C-x j b"), "(f a) ,b|");
    // できないとき
    for (k, from, msg) in [
        ("C-x j s", "a| b", "対の中ではない"),
        ("C-x j s", "(a|)", "括弧の後ろに、入れるものが無い"),
        ("C-x j S", "(a|)", "括弧の前に、入れるものが無い"),
        ("C-x j b", "(|)", "括弧の中に、出すものが無い"),
    ] {
        assert_eq!(press_at(&mut e, from, k), from);
        assert_eq!(echo(&e), msg, "{k}: {from}");
    }
    // 1 回の undo で戻る
    press_at(&mut e, "f(a|), b, c", "C-u 2 C-x j s");
    assert_eq!(text(&e), "f(a, b, c)");
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "f(a), b, c");
}

#[test]
fn 組み替えた行の字下げを直す() {
    let (mut e, _t) = lang_ed("a.rs");
    for (k, from, to) in [
        // 閉じだけの行は、行のまま動かす
        (
            "C-x j s",
            "if x {\n    a;|\n}\nfoo(\n    b,\n);\nc\n",
            "if x {\n    a;|\n    foo(\n        b,\n    );\n}\nc\n",
        ),
        ("C-x j b", "if x {\n    a|;\n    b;\n}\nc", "if x {\n    a|;\n}\nb;\nc"),
        ("C-x j b", "if x {\n    a|;\n    b;\n}", "if x {\n    a|;\n}\nb;"),
        ("C-x j s", "f(a|)\n    b\n", "f(a|\n    b)\n"),
        ("C-x j u", "if x {\n    a|;\n    if y {\n        b;\n    }\n}\n", "if x \na|;\nif y {\n    b;\n}\n\n"),
        ("C-x j x", "if x {\n    |foo(\n        1,\n    )\n}\n", "if x |foo(\n    1,\n)\n"),
    ] {
        assert_eq!(press_at(&mut e, from, k), to, "{k}: {from}");
    }
    // 行の中の形は保つ（Lisp の引数のそろえなど）
    let (mut l, _t2) = lang_ed("a.scm");
    assert_eq!(press_at(&mut l, "(foo a|)\n(list 1\n      2)\n", "C-x j s"), "(foo a|\n  (list 1\n        2))\n");
    // 字下げで意味の変わる言語では、触らない
    let (mut p, _t3) = lang_ed("a.py");
    assert_eq!(press_at(&mut p, "f(a|,\n  b)\n", "C-x j b"), "f(a|),\n  b\n");
}

#[test]
fn 括弧を外す_替える_囲む() {
    let (mut e, _t) = lang_ed("a.rs");
    set(&mut e, "editor.pairs = [\"「」\", \"$$\"]");
    for (k, from, to) in [
        ("C-x j u", "f((a|))", "f(a|)"),
        ("C-u 2 C-x j u", "f((a|))", "fa|"),
        ("C-x j u", "f(\"a|(\")", "f(a|()"),
        ("C-x j r [", "(a|)", "[a|]"),
        ("C-x j r }", "f(|a, b)", "f{|a, b}"),
        ("C-x j r $", "f(\"|a\")", "f($|a$)"),
        ("C-x j r 「", "(a|)", "「a|」"),
        ("C-x j w (", "|a b", "(|a) b"),
        ("C-x j w \"", "fo|o.x(1) b", "\"|foo.x(1)\" b"),
        ("C-SPC C-e C-x j w {", "x |a b", "x {|a b}"),
        ("C-x j x", "y + f.g(|a, b)", "y + |a"),
        ("C-x j x", "if x { |foo(1) }", "if x |foo(1)"),
        ("C-SPC C-e C-b C-x j x", "f(|a, b)", "a, b|"),
    ] {
        assert_eq!(press_at(&mut e, from, k), to, "{k}: {from}");
    }
    // 2 文字以上の対
    let (mut h, _t2) = lang_ed("a.html");
    for (k, from, to) in [
        ("C-x j u", "<p>a <b>|c</b></p>", "<p>a |c</p>"),
        ("C-x j u", "<div>\n|a\n</div>\nb", "|a\nb"),
        ("C-x j r < e m RET", "<b>c|</b>", "<em>c|</em>"),
        ("C-x j w < p SPC i d = x RET", "|a.b c", "<p id=x>|a.b</p> c"),
        ("C-x j s", "<b>a|</b> c", "<b>a| c</b>"),
        ("C-x j b", "<b>a| c</b>", "<b>a|</b> c"),
    ] {
        assert_eq!(press_at(&mut h, from, k), to, "{k}: {from}");
    }
    let (mut x, _t3) = lang_ed("a.tex");
    let to = "\\begin{center}|{a}\\end{center}";
    assert_eq!(press_at(&mut x, "|{a}", "C-x j w \\ c e n t e r RET"), to);
    for (k, from, msg) in [
        ("C-x j r z", "(a|)", "z は、対の文字ではない"),
        ("C-x j r RET", "(a|)", "Quit"),
        ("C-x j w", "a|", "ポイントの後ろに何も無い"),
        ("C-x j x", "|a", "対の中ではない"),
    ] {
        assert_eq!(press_at(&mut e, from, k), from);
        assert_eq!(echo(&e), msg, "{k}: {from}");
    }
    // 文字を待っている間の C-g（クライアントは優先の経路で送る）
    press_at(&mut e, "(a|)", "C-x j r");
    assert_eq!(echo(&e), "対を次のものに替える: ");
    e.keyboard_quit(1);
    typing(&mut e, 1, "z");
    assert_eq!(text(&e), "(az)");
    // カーソルごとに
    press_at(&mut e, "|x(a)\nx(b)\n", "C-x m a C-f C-f C-x j r [");
    assert_eq!((text(&e).as_str(), e.cursor_count(1)), ("x[a]\nx[b]\n", 2));
}

#[test]
fn 括弧の釣り合いを保って消す() {
    let (mut e, _t) = lang_ed("a.scm");
    set(&mut e, "[mode.scheme.editor]\nstrict_pairs = true");
    for (k, from, to) in [
        ("DEL", "(a)|", "(a|)"),
        ("DEL", "(|a)", "|(a)"),
        ("DEL", "x(|)", "x|"),
        ("DEL", "(ab|)", "(a|)"),
        ("DEL", "\"a\"|", "\"a|\""),
        ("DEL", "a)|", "a|"),
        ("C-d", "|(a)", "(|a)"),
        ("C-d", "(|)x", "|x"),
        ("C-d", "(a|)", "(a)|"),
        ("C-d", "(f #\\(|)", "(f #\\()|"),
        ("C-k", "(a |b c) d", "(a |) d"),
        ("C-k", "|(a\n b) c\nd", "|\nd"),
        ("C-k", "(\"a| b)\" c)", "(\"a|\" c)"),
        ("C-k", "(a|\nb)", "(a|b)"),
        ("C-k", "(a|)", "(a|)"),
        ("M-d", "|foo (a)", "| (a)"),
        ("M-d", "(a|) b", "(a|) b"),
        ("M-DEL", "(a) (|b)", "(a) (|b)"),
        ("C-SPC C-e C-w", "a |(b) c", "a |"),
        ("C-SPC C-f C-f C-f C-w", "(a |b) c", "(a b) |c"),
        ("C-SPC C-f C-f C-f C-u C-w", "(a |b) c", "(a |c"),
    ] {
        assert_eq!(press_at(&mut e, from, k), to, "{k}: {from}");
    }
    press_at(&mut e, "(a|) b", "M-d");
    assert_eq!(echo(&e), "括弧の片方だけが残るので消さない: )（C-u C-w なら、それでも消す）");
    // ほかの言語では、ふつうに消す
    e.cur_mut(1).lang = crate::syntax::detect(Path::new("a.rs"));
    let b = e.views[&1].buf;
    e.forget_local(b);
    assert_eq!(press_at(&mut e, "(a)|", "DEL"), "(a|");
}

#[test]
fn 対にする文字を設定で足す() {
    let (mut e, _t) = ext_ed("", "");
    set(&mut e, "editor.pairs = [\"「」\", \"$$\"]");
    let type_in = |e: &mut Editor, from: &str, s: &str| {
        press_at(e, from, "C-f C-b");
        e.set_point(1, from.find('|').unwrap());
        typing(e, 1, s);
        let (mut t, p) = (text(e), e.point(1));
        t.insert(p, '|');
        t
    };
    assert_eq!(type_in(&mut e, "| ", "「"), "「|」 ");
    assert_eq!(type_in(&mut e, "| ", "「あ」"), "「あ」| ", "閉じは飛び越える");
    assert_eq!(type_in(&mut e, "| ", "$x$"), "$x$| ");
    assert_eq!(press_at(&mut e, "「|」", "DEL"), "|");
    assert_eq!(press_at(&mut e, "a |「b「c」」 d", "C-M-f"), "a 「b「c」」| d", "S 式の移動でも数える");
    // 2 文字以上の対
    set(&mut e, "editor.pairs = [\"<% %>\", \"{% %}\", \"** **\", \"begin end\"]");
    assert_eq!(type_in(&mut e, "| ", "<%"), "<%|%> ");
    assert_eq!(type_in(&mut e, "| ", "<% a %>"), "<% a %>| ", "閉じは飛び越える");
    assert_eq!(type_in(&mut e, "| ", "{%"), "{%|%} ", "入れ済みの閉じ括弧を使う");
    assert_eq!(type_in(&mut e, "| ", "**a**"), "**a**| ");
    assert_eq!(type_in(&mut e, "| ", "begin"), "begin| ", "語には、閉じを入れない");
    assert_eq!(press_at(&mut e, "a <%|%>", "DEL"), "a |");
    assert_eq!(press_at(&mut e, "|begin a end b", "C-M-f"), "begin a end| b");
    assert_eq!(press_at(&mut e, "|a b", "C-x j w <"), "<%|a%> b");
    // 書き方の誤り
    let v = |s: &str| crate::config::Settings::default().set("editor.pairs", &s.parse().unwrap());
    assert!(v("[\"<>\", \"<% %>\"]").is_ok());
    for bad in ["[\"a b\"]", "[\"<% \"]", "[\"a  bb\"]", "[\"ab\"]", "[\"(\"]", "[\"「」」\"]", "[\"\\\\\\\\\"]", "[1]"]
    {
        assert!(v(bad).is_err(), "{bad}");
    }
}

#[test]
fn バッファの端まで範囲を伸ばす() {
    let mut e = ed("abc\ndef\nghi\n");
    keys(&mut e, "C-n C-f C-SPC M->");
    assert_eq!((e.region(1).unwrap(), e.cur(1).mark_active), (5..12, true));
    keys(&mut e, "M-<");
    assert_eq!((e.region(1).unwrap(), e.cur(1).mark_active), (0..5, true));
    // 選んでいなければ、元の所にマークを置く
    keys(&mut e, "C-g C-f M->");
    assert_eq!((e.mark(1), e.cur(1).mark_active, echo(&e).as_str()), (Some(1), false, "マークを置いた"));
}

#[test]
fn 同じ語にカーソルを足して編集する() {
    let (mut e, _t) = ext_ed("foo foobar\n foo(foo);\nend foo\n", "");
    e.resize(1, 60, 10);
    keys(&mut e, "M-< C-f M-n");
    assert_eq!((e.cursor_count(1), e.region(1).unwrap()), (1, 0..3), "まず語を選ぶ");
    keys(&mut e, "M-n");
    assert_eq!((e.region(1).unwrap(), echo(&e).as_str()), (12..15, "カーソルは 2 個"), "語の途中のものは選ばない");
    // いまの所には残さずに次へ、最後に足したものを外す
    keys(&mut e, "C-x m s M-n");
    assert_eq!((e.region(1).unwrap(), e.other_cursors(1)), (26..29, vec![(3, Some(0)), (19, Some(16))]));
    keys(&mut e, "M-n");
    assert_eq!(echo(&e), "これより後ろには、同じものは無い");
    keys(&mut e, "C-x m u");
    assert_eq!((e.region(1).unwrap(), e.cursor_count(1)), (16..19, 2));
    keys(&mut e, "M-n");
    assert!(mode_line(&mut e).contains("mc:3"), "{}", mode_line(&mut e));
    // ほかのカーソルは反転、範囲は色付き
    let styled = |e: &mut Editor, st: u8| {
        let (rows, _) = e.render(1).unwrap();
        rows.iter().flatten().filter(|s| s.style == st).map(|s| s.text.clone()).collect::<Vec<_>>()
    };
    assert_eq!(styled(&mut e, style::CURSOR), [" ", ")"]);
    assert_eq!(styled(&mut e, style::REGION), ["foo", "foo", "foo"]);
    // 消して打つ
    keys(&mut e, "C-w");
    typing(&mut e, 1, "ba");
    assert_eq!(text(&e), "ba foobar\n foo(ba);\nend ba\n");
    assert_eq!(styled(&mut e, style::REGION).len(), 0);
    keys(&mut e, "C-a M-f DEL");
    assert_eq!(text(&e), "b foobar\n fo(ba);\nend ba\n".replace("end ba", "en ba"));
    // undo は 1 回で、すべてのカーソルの分。カーソルも戻る
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "ba foobar\n foo(ba);\nend ba\n");
    assert_eq!((e.point(1), e.other_cursors(1)), (23, vec![(2, None), (14, None)]));
    typing(&mut e, 1, "!");
    assert_eq!(text(&e), "ba! foobar\n foo!(ba);\nend! ba\n");
    // C-g で 1 つに戻す（クライアントは優先の経路で送る）
    e.keyboard_quit(1);
    assert_eq!((e.cursor_count(1), echo(&e).as_str()), (1, "カーソルを 1 つに戻した"));
    typing(&mut e, 1, "?");
    assert_eq!(text(&e), "ba! foobar\n foo!(ba);\nend!? ba\n");
}

#[test]
fn カーソルごとに_kill_して_yank_する() {
    let (mut e, _t) = ext_ed("a1 x\nb22 x\nc x\n", "");
    keys(&mut e, "M-< C-SPC C-n C-n C-n C-x m l");
    assert_eq!((e.cursor_count(1), e.point(1)), (3, 11), "行の頭で終わっていれば、その行は含めない");
    keys(&mut e, "M-d C-e");
    keys(&mut e, "C-y");
    assert_eq!(text(&e), " xa1\n xb22\n xc\n");
    assert_eq!(e.kill_ring[0], "a1\nb22\nc");
    // 続けて kill すれば、カーソルごとに足す
    keys(&mut e, "C-a C-d");
    keys(&mut e, "C-k C-k C-y");
    assert_eq!(e.kill_ring[0], "xa1\nxb22\nxc\n");
    assert_eq!(text(&e), "xa1\nxb22\nxc\n");
    // 1 つに戻した後は、つないだものが入る。ほかで kill したものは、どのカーソルにも同じものが入る
    keys(&mut e, "C-g M-> C-y");
    assert_eq!(text(&e), "xa1\nxb22\nxc\nxa1\nxb22\nxc\n");
    keys(&mut e, "M-< C-SPC C-n C-n C-x m l");
    eval(&mut e, "(kill-new \"Z\")");
    keys(&mut e, "C-y");
    assert!(text(&e).starts_with("Zxa1\nZxb22\nxc\n"), "{}", text(&e));
    keys(&mut e, "M-y");
    assert!(
        text(&e).starts_with("xa1\nxb22\nxc\nxa1\nxb22\nxc\nxa1") || text(&e).starts_with("xa1\nxb22\nxc\n"),
        "{}",
        text(&e)
    );
}

#[test]
fn カーソルを_1_つに戻すときとまとめるとき() {
    let (mut e, _t) = ext_ed("ab\nabc\nab\n", "(define-command! \"star\" \"\" (lambda () (insert! \"*\")))");
    keys(&mut e, "M-< C-x m a");
    assert_eq!((e.cursor_count(1), e.region(1).unwrap()), (2, 0..2), "範囲が無ければ、ポイントの語の全部");
    // C-g は、まず範囲を解く
    keys(&mut e, "C-g");
    assert_eq!((e.cursor_count(1), e.cur(1).mark_active), (2, false));
    // 拡張のコマンドは 1 回だけ。決めれば、カーソルごとに
    mx(&mut e, "star");
    assert_eq!(text(&e), "ab*\nabc\nab\n");
    eval(&mut e, "(each-cursor-command! \"star\" #t)");
    mx(&mut e, "star");
    assert_eq!(text(&e), "ab**\nabc\nab*\n");
    // 同じ位置に来たら 1 つに
    keys(&mut e, "M-<");
    assert_eq!(e.cursor_count(1), 1);
    // ほかのバッファかウィンドウへ移ったら 1 つに
    keys(&mut e, "C-x m a C-x 2");
    assert_eq!(e.cursor_count(1), 2);
    keys(&mut e, "C-x o C-x o");
    assert_eq!((e.cursor_count(1), e.views[&1].cursors_len()), (1, 0));
    keys(&mut e, "C-g C-x m a C-x b * M e s s a g e s * RET");
    assert_eq!((e.cur(1).name.as_str(), e.cursor_count(1)), ("*Messages*", 1));
    keys(&mut e, "C-x b RET");
    assert_eq!(e.cursor_count(1), 1);
    // 1 つのカーソルができなくても、ほかでできればよい
    let (mut e, _t) = ext_ed("a\nb", "");
    keys(&mut e, "M-< C-SPC C-n C-e C-x m l");
    assert_eq!(e.cursor_count(1), 2);
    keys(&mut e, "C-f");
    assert_eq!((e.point(1), e.other_cursors(1)), (3, vec![(2, None)]));
    // 前の方へ足す。範囲を選んで始めれば、語の途中のものも
    let (mut e, _t) = ext_ed("xay\nxa\n", "");
    keys(&mut e, "M-> C-b C-SPC C-b M-p");
    assert_eq!((e.region(1).unwrap(), e.point(1)), (1..2, 1), "ポイントは同じ側");
    keys(&mut e, "M-p");
    assert_eq!(echo(&e), "これより前には、同じものは無い");
    keys(&mut e, "C-g C-g");
    // 多すぎれば足さない
    let (mut e, _t) = ext_ed(&"q\n".repeat(1200), "");
    keys(&mut e, "M-< C-x m a");
    assert_eq!((e.cursor_count(1), echo(&e).as_str()), (1, "カーソルが多すぎる（1000 個まで）"));
}

#[test]
fn カーソルごとに括弧を補い_読み取り専用なら戻す() {
    let t = Tmp::new("cursors-rs");
    let (mut e, _) = opened(&t, "a.rs", "fn a\nfn b\n");
    e.ext_start_now(vec![]);
    e.resize(1, 60, 10);
    keys(&mut e, "M-< C-e C-SPC C-n C-e C-x m l");
    typing(&mut e, 1, "() {");
    keys(&mut e, "RET");
    typing(&mut e, 1, "x");
    assert_eq!(text(&e), "fn a() {\n    x\n}\nfn b() {\n    x\n}\n", "対の補完と字下げ");
    let before = (e.point(1), e.other_cursors(1));
    // 1 つでも読み取り専用の所にかかれば、すべて戻す
    eval(&mut e, "(put-read-only! 0 14)");
    keys(&mut e, "DEL");
    assert_eq!(text(&e), "fn a() {\n    x\n}\nfn b() {\n    x\n}\n");
    assert_eq!((e.point(1), e.other_cursors(1)), before);
    // Scheme から
    assert_eq!(eval(&mut e, "(cursors)"), "((14 #false))");
    eval(&mut e, "(begin (clear-cursors!) (goto-char! 0) (add-cursor! 5 3))");
    assert_eq!(e.other_cursors(1), [(5, Some(3))]);
    assert_eq!(eval(&mut e, "(buffer-matches \"fn\" #t)"), "((0 2) (17 19))");
}

/// カーソルが多いときの速さ（ふだんは走らせない）
#[test]
#[ignore]
fn カーソルが多いときの速さ() {
    let t = Tmp::new("cursors-many");
    let (mut e, _) = opened(&t, "a.rs", &"let foo = bar(foo, 1);\n".repeat(500));
    e.ext_start_now(vec![]);
    e.resize(1, 100, 40);
    keys(&mut e, "M-< M-f C-f");
    let time = |e: &mut Editor, what: &str, k: &str| {
        let at = std::time::Instant::now();
        keys(e, k);
        e.render(1);
        println!("1000 個: {what} {:?}", at.elapsed());
    };
    time(&mut e, "足す", "C-x m a");
    assert_eq!(e.cursor_count(1), 1000);
    time(&mut e, "消す", "C-w");
    time(&mut e, "打つ", "x");
    time(&mut e, "括弧", "(");
    time(&mut e, "動く", "C-f");
    time(&mut e, "undo", "C-/");
}

/// 元の位置から `foo` と打って戻り、3 行を消した状態（枝が 2 つ）で、履歴を開く
fn undo_ed() -> (Editor, Tmp) {
    let (mut e, t) = ext_ed("a\nb\nc\nd\n", "");
    e.resize(1, 70, 24);
    keys(&mut e, "M-<");
    typing(&mut e, 1, "X");
    keys(&mut e, "C-e");
    typing(&mut e, 1, "foo");
    keys(&mut e, "C-/ M-< C-SPC C-n C-n C-n C-w C-x u");
    (e, t)
}

/// 履歴の一覧（時刻は `T` にする）
fn undo_rows(e: &Editor) -> Vec<String> {
    let b = e.buffer_by_name("*undo-tree*").expect("一覧がある");
    let re = regex::Regex::new(r"\d\d:\d\d:\d\d").unwrap();
    let text = e.bufs[&b].buf.text();
    text.lines().skip(3).map(|l| re.replace(l, "T").into_owned()).collect()
}

#[test]
fn undo_の履歴を木で見せて移る() {
    let (mut e, _t) = undo_ed();
    assert_eq!(e.cur(1).name, "*undo-tree*");
    let rows = undo_rows(&e);
    assert_eq!(rows, ["● T  - 3 行 \"Xa\"  ← いま", "│ ○ T  + \"foo\"", "├─╯", "○ T  + \"X\"", "○ 始め  [保存]",],);
    let src = e.buffer_by_name("t").unwrap();
    let text = |e: &Editor| e.bufs[&src].buf.text();
    let line = |e: &Editor| e.cur(1).buf.line_of(e.point(1));
    assert_eq!((text(&e).as_str(), line(&e)), ("d\n", 3));
    // 古い方へ。元のバッファもすぐ変わる
    keys(&mut e, "n");
    assert_eq!((text(&e).as_str(), line(&e)), ("Xa\nb\nc\nd\n", 6));
    assert_eq!(undo_rows(&e)[3], "● T  + \"X\"  ← いま");
    assert_eq!(undo_rows(&e)[0], "○ T  - 3 行 \"Xa\"");
    keys(&mut e, "C-u 5 n");
    assert_eq!(text(&e), "a\nb\nc\nd\n");
    keys(&mut e, "n");
    assert_eq!(echo(&e), "これより古い時点は無い");
    // 新しい方へは、最後に通った枝へ
    keys(&mut e, "p p");
    assert_eq!(text(&e), "d\n");
    keys(&mut e, "p");
    assert_eq!(echo(&e), "これより新しい時点は無い");
    // 隣の枝へ
    keys(&mut e, "f");
    assert_eq!((text(&e).as_str(), line(&e)), ("Xafoo\nb\nc\nd\n", 4));
    keys(&mut e, "n p");
    assert_eq!(text(&e), "Xafoo\nb\nc\nd\n", "通った枝へ進む");
    keys(&mut e, "b");
    assert_eq!(text(&e), "d\n");
    // 分かれ目では、redo で進む枝の隣へ
    keys(&mut e, "n f");
    assert_eq!(text(&e), "Xafoo\nb\nc\nd\n");
    keys(&mut e, "n b");
    assert_eq!(text(&e), "d\n");
    keys(&mut e, "l");
    assert_eq!(text(&e), "a\nb\nc\nd\n");
    keys(&mut e, "f");
    assert_eq!(echo(&e), "ここに、ほかの枝は無い");
    // C-g は、開いたときの内容に戻して閉じる（クライアントは優先の経路で送る）
    e.keyboard_quit(1);
    assert_eq!((e.cur(1).name.as_str(), text(&e).as_str()), ("t", "d\n"));
    assert!(e.views[&1].wins.others.is_empty(), "分けたウィンドウは消す");
    // 元のバッファの undo は、続きから
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "Xa\nb\nc\nd\n");
}

#[test]
fn undo_の履歴の行を選ぶ_差分を見る() {
    let (mut e, _t) = undo_ed();
    let src = e.buffer_by_name("t").unwrap();
    keys(&mut e, "d");
    assert_eq!(echo(&e), "履歴を開いたときから変わっていない");
    keys(&mut e, "f d");
    assert_eq!(e.cur(1).name, "*diff t*");
    let diff = e.cur(1).buf.text();
    assert!(diff.contains("+Xafoo\n+b\n+c\n d\n"), "{diff}");
    // 差分の u で、その変更を戻せる。q で元のバッファへ
    keys(&mut e, "u");
    assert_eq!(e.bufs[&src].buf.text(), "d\n");
    keys(&mut e, "q");
    assert_eq!(e.cur(1).name, "t");
    // ほかで編集していたら、作り直してから動く
    keys(&mut e, "C-x o g");
    assert_eq!(undo_rows(&e).len(), 6, "{:?}", undo_rows(&e));
    // 打ちかけやリージョンがあれば、C-g はそれをやめるだけ
    keys(&mut e, "C-SPC");
    e.keyboard_quit(1);
    assert_eq!(e.cur(1).name, "*undo-tree*");
    // ポイントを動かして RET
    keys(&mut e, "M-> C-p RET");
    assert_eq!((e.cur(1).name.as_str(), e.bufs[&src].buf.text().as_str()), ("t", "a\nb\nc\nd\n"));
    // 履歴の無いバッファと、読み取り専用のバッファ
    e.cur_mut(1).buf.clear_undo();
    keys(&mut e, "C-x u");
    assert_eq!(echo(&e), "t に undo の履歴は無い");
    typing(&mut e, 1, "z");
    e.cur_mut(1).read_only = true;
    keys(&mut e, "C-x u n");
    assert!(echo(&e).contains("読み取り専用"), "{}", echo(&e));
    assert!(eval(&mut e, "(undo-goto! (get-buffer \"t\") 999)").contains("読み取り専用"));
}

/// 大きな履歴を開く速さと、移る速さ（`cargo test --release -- --ignored undo_の履歴の速さ --nocapture`）
#[test]
#[ignore]
fn undo_の履歴の速さ() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 70, 40);
    for i in 0..10_000 {
        e.cur_mut(1).buf.edit(0..0, "x");
        e.cur_mut(1).buf.undo_boundary();
        if i % 7 == 0 {
            e.cur_mut(1).buf.undo();
        }
    }
    let at = std::time::Instant::now();
    keys(&mut e, "C-x u");
    let open = at.elapsed();
    let at = std::time::Instant::now();
    keys(&mut e, "n n n n n p p p p p");
    println!("10000 個: 開く {open:?}、1 回移る {:?}", at.elapsed() / 10);
    assert!(undo_rows(&e).len() > 1000);
}

#[test]
fn undo_の履歴のあらましは_所ごとにまとめる() {
    let (mut e, _t) = ext_ed("foo foo\n", "");
    e.resize(1, 70, 24);
    keys(&mut e, "M-< C-x m a C-w");
    typing(&mut e, 1, "bar");
    keys(&mut e, "C-g C-x u");
    assert_eq!(undo_rows(&e)[..2], ["● T  + \"bar\"（2 か所）  ← いま", "○ T  - \"foo\"（2 か所）"]);
}

#[test]
fn undo_の履歴の絵() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 70, 40);
    // 始めから 3 つの枝。2 つ目は長い
    for s in ["1", "2", "3"] {
        typing(&mut e, 1, s);
        if s == "2" {
            keys(&mut e, "RET");
            typing(&mut e, 1, "2");
            keys(&mut e, "C-/ C-/");
        }
        keys(&mut e, "C-/");
    }
    keys(&mut e, "C-x u");
    let rows = undo_rows(&e);
    assert_eq!(
        rows,
        [
            "○ T  + \"3\"",
            "│ ○ T  + \"2\"",
            "│ ○ T  + (空白か改行)",
            "│ ○ T  + \"2\"",
            "│ │ ○ T  + \"1\"",
            "├─┴─╯",
            "● 始め  [保存]  ← いま",
        ],
    );
    // 並べる数を減らしても、いまの時点までは並べる
    keys(&mut e, "q");
    for _ in 0..150 {
        typing(&mut e, 1, "a");
        keys(&mut e, "C-e");
    }
    eval(&mut e, "(use-mode undo-tree-mode (option limit 20))");
    keys(&mut e, "C-x u");
    let rows = undo_rows(&e);
    assert_eq!((rows.len(), rows[0].as_str()), (102, "55 個の古い時点は並べていない"));
    keys(&mut e, "C-u 1 5 0 n");
    assert_eq!(undo_rows(&e).last().unwrap(), "● 始め  [保存]  ← いま", "並べていない時点へ移れば、並べ直す");
}

#[test]
fn 長い注記は字下げして折り返す() {
    let (mut e, _t) = ext_ed("  ab\ncd", "");
    e.resize(1, 20, 10);
    eval(&mut e, r#"(put-annotation! 2 4 "あいうえおかきくけこさし" 'dim 2)"#);
    let rows = screen_trim(&mut e);
    assert_eq!(&rows[..4], ["  ab", "  あいうえおかきく", "  けこさし", "cd"], "{rows:?}");
    keys(&mut e, "M-< C-n");
    assert_eq!(cursor(&mut e), (0, 3));
    assert_eq!(eval(&mut e, "(remove-annotations! 5 7)"), "0");
    assert_eq!(eval(&mut e, "(remove-annotations! 0 7)"), "1");
    assert_eq!(&screen_trim(&mut e)[..2], ["  ab", "cd"]);
    assert!(eval(&mut e, r#"(put-annotation! 2 2 "x" 'dim 0)"#).contains("範囲が空"));
}

#[test]
fn markdown_を構造を保って訳す() {
    let (port, got) = fake_llama(|s| match s {
        "Same" => "Same".into(),
        "Broken `x`" => "壊れた".into(),
        "Pipe cell" => "列|増える".into(),
        s => format!("訳({s})").replace("Long description", "長い説明"),
    });
    let src = "---\ntitle: Front matter\n---\n# Getting started\n\n## Same\n\n## some-crate\n\n<div>\n<img\nalt=\"Alt words\">\n</div>\n\n[![Badge img](a)](b)\n\nA paragraph that\nspans lines with `code`.\n\n- Item one\n  continued\n- [link only](#x)\n- [ ] Task item\n\n> Quoted text\n\n| Name | Description |\n|---|:-:|\n| `a` | Long description |\n| Pipe cell | x \\| y zz |\n\n```sh\n# Not a heading\ncat x | grep y\n```\n\n    | indented code\n\nBroken `x`\n\n日本語の段落。\n\n[ref]: https://example.com/a\nLast one\n";
    let (mut e, _t) = ext_ed(src, &tr_scm(port));
    e.resize(1, 80, 60);
    // 訳すものが無ければ、出したものは元と同じ
    keys(&mut e, "C-c T m");
    ext_wait_for(&mut e, "Markdown", |e| echo(e).contains("Markdown の翻訳が終わった"));
    assert!(echo(&e).contains("、2 件は原文のまま"), "{}", echo(&e));
    let b = e.buffer_by_name(&format!("*translation: {}*", e.cur(1).name)).expect("結果のバッファ");
    let want = "---\ntitle: Front matter\n---\n# 訳(Getting started) (Getting started)\n\n## Same\n\n## some-crate\n\n<div>\n<img\nalt=\"Alt words\">\n</div>\n\n[![Badge img](a)](b)\n\n訳(A paragraph that spans lines with `code`.)\n\n- 訳(Item one continued)\n- [link only](#x)\n- [ ] 訳(Task item)\n\n> 訳(Quoted text)\n\n| 訳(Name)  | 訳(Description) |\n|-----------|:---------------:|\n| `a`       | 訳(長い説明)    |\n| Pipe cell | 訳(x \\| y zz)   |\n\n```sh\n# Not a heading\ncat x | grep y\n```\n\n    | indented code\n\nBroken `x`\n\n日本語の段落。\n\n[ref]: https://example.com/a\n訳(Last one)\n";
    assert_eq!(e.bufs[&b].buf.text(), want);
    assert_eq!(e.bufs[&b].lang.map(|l| l.name), Some("markdown"));
    assert!(e.bufs[&b].read_only && !e.bufs[&b].buf.is_modified());
    assert_eq!(text(&e), src);
    assert!(!got.lock().unwrap().iter().any(|x| x.1.contains("grep") || x.1.contains("Badge")));
}

#[test]
fn 翻訳をやめる() {
    let (port, got) = fake_llama(|s| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        format!("訳{s}")
    });
    let (mut e, _t) = ext_ed("aa one\n\nbb two\n\ncc three\n\ndd four\n", &tr_scm(port));
    keys(&mut e, "C-c T q");
    assert_eq!(echo(&e), "動いている翻訳は無い");
    keys(&mut e, "C-x h C-c T t");
    ext_wait_for(&mut e, "1 つ目", |e| echo(e).contains("翻訳中... 1/4"));
    keys(&mut e, "C-c T q");
    assert_eq!(echo(&e), "翻訳をやめた");
    let n = got.lock().unwrap().len();
    std::thread::sleep(std::time::Duration::from_millis(250));
    e.poll_ext();
    assert!(got.lock().unwrap().len() <= n + 1, "続きを送らない");
}

#[test]
fn 外のプロバイダには確かめてから送る() {
    let (port, got) = fake_http(|head, body| {
        if !head.to_ascii_lowercase().contains("authorization: deepl-auth-key secret-key:fx\r\n") {
            return (403, r#"{"message":"no"}"#.into());
        }
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let t = format!("訳{}", v["text"][0].as_str().unwrap());
        (200, serde_json::json!({"translations":[{"detected_source_language":"EN","text":t}]}).to_string())
    });
    let t = Tmp::new("deepl");
    std::fs::write(t.path("key"), "secret-key:fx\n").unwrap();
    let scm = format!(
        "(require \"syake/translate\")\n(require \"syake/deepl\")\n(translate-set! 'provider \"deepl\")\n(deepl-set! 'endpoint \"http://127.0.0.1:{port}\")\n(deepl-set! 'key '(env \"SYAKE_TEST_NO_SUCH_KEY\"))\n"
    );
    let (mut e, _t) = ext_ed("Confidential text\n", &scm);
    e.resize(1, 100, 30);
    keys(&mut e, "C-c T t");
    assert!(echo(&e).contains("DeepL: 環境変数 SYAKE_TEST_NO_SUCH_KEY に API キーが無い"), "{}", echo(&e));
    // キーをコマンドから取り出す
    let file = t.path("key").display().to_string().replace('\\', "/");
    #[cfg(unix)]
    let cmd = format!("'(command \"cat\" \"{file}\")");
    #[cfg(windows)]
    let cmd = format!("'(command \"cmd.exe\" \"/d\" \"/c\" \"type\" \"{}\")", file.replace('/', "\\\\"));
    eval(&mut e, &format!("(deepl-set! 'key {cmd})"));
    let ask = |e: &mut Editor| {
        keys(e, "C-c T t");
        ext_wait_for(e, "確かめる", |e| e.buffer_by_name("*ai-send*").is_some());
        let s = screen(e).join("\n");
        assert!(s.contains(&format!("DeepL（127.0.0.1:{port}）へ 1 件、17 文字を送る？")), "{s}");
        assert!(s.contains("Confidential text"), "{s}");
    };
    // 断れば、何も送らない
    ask(&mut e);
    keys(&mut e, "n");
    assert_eq!(echo(&e), "送るのをやめた");
    assert!(e.buffer_by_name("*ai-send*").is_none());
    assert!(got.lock().unwrap().is_empty());
    ask(&mut e);
    keys(&mut e, "y");
    ext_wait_for(&mut e, "DeepL", |e| echo(e).contains("段落の翻訳が終わった（1 件）"));
    let b = e.buffer_by_name("*translation*").unwrap();
    assert!(e.bufs[&b].buf.text().contains("訳Confidential text"), "{}", e.bufs[&b].buf.text());
    let (head, body) = got.lock().unwrap()[0].clone();
    assert!(head.starts_with("POST /v2/translate "), "{head}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v, serde_json::json!({"text":["Confidential text"],"target_lang":"JA","formality":"prefer_less"}));
    // キーは、どのバッファにも残らない
    assert!(e.bufs.values().all(|x| !x.buf.text().contains("secret-key")));
}

#[test]
fn 翻訳のプロバイダを選ぶ() {
    let (mut e, _t) = ext_ed("", "");
    e.resize(1, 100, 20);
    keys(&mut e, "C-c T p");
    typing(&mut e, 1, "deepl");
    keys(&mut e, "RET");
    assert_eq!(echo(&e), "翻訳に DeepL を使う");
    keys(&mut e, "C-c T s");
    assert_eq!(echo(&e), "翻訳: DeepL → ja");
    keys(&mut e, "C-c T k");
    assert_eq!(echo(&e), "この syake が起動した翻訳サーバーは動いていない");
}

#[test]
fn 訳す前の判定と確かめ() {
    let (mut e, _t) = ext_ed("", "(require \"syake/translate\")");
    let v = eval(&mut e, r#"(translate-strip-comment "/**\n * Hello there,\n * world. */")"#);
    assert_eq!(v, "Hello there, world.");
    assert_eq!(eval(&mut e, r#"(translate-strip-comment "/// See `# x`.")"#), "See `# x`.");
    assert_eq!(eval(&mut e, r#"(translate-worth? "Emacs 側は jsonrpc.el を使う" 10)"#), "#false");
    assert_eq!(eval(&mut e, r#"(translate-worth? "uses jsonrpc.el here" 10)"#), "#true");
    assert_eq!(eval(&mut e, r#"(translate-lost "`a.b` and https://x.y/z." "`aXb` https://x.y/z.")"#), r#"("`a.b`")"#);
    // 英語に訳すなら、日本語の文だけ
    eval(&mut e, "(translate-set! 'target \"en\")");
    assert_eq!(eval(&mut e, r#"(translate-worth? "日本語の文です" 10)"#), "#true");
    assert_eq!(eval(&mut e, r#"(translate-worth? "plain english text" 10)"#), "#false");
    assert!(
        eval(&mut e, "(translate-set! 'no-such 1)")
            .contains("translate-mode に no-such という設定は無い（provider、target、")
    );
}

#[test]
fn 拡張の正規表現と環境変数() {
    let (mut e, _t) = ext_ed("", "");
    assert_eq!(eval(&mut e, r#"(regex-match "(a)(x)?(\\d+)" "ba12")"#), r#"("a12" "a" #false "12")"#);
    assert_eq!(eval(&mut e, r#"(regex-match "z" "ba12")"#), "#false");
    assert_eq!(eval(&mut e, r#"(regex-match-all "[a-z](\\d)" "a1 b2")"#), r#"(("a1" "1") ("b2" "2"))"#);
    assert_eq!(eval(&mut e, r#"(regex-replace-all "(\\w)=(\\w)" "a=b" "$2=$1")"#), "b=a");
    assert!(eval(&mut e, r#"(regex-match "(" "x")"#).contains("正規表現の誤り"));
    assert_eq!(eval(&mut e, r#"(getenv "SYAKE_TEST_NO_SUCH_ENV")"#), "#false");
    assert_eq!(eval(&mut e, "(system-type)"), std::env::consts::OS);
    #[cfg(unix)]
    {
        eval(
            &mut e,
            r#"(start-process '("sh" "-c" "echo $SYAKE_T") (lambda (s) (insert! (trim s))) (lambda (c) (insert! "!")) '(("SYAKE_T" . "v1")))"#,
        );
        ext_wait_for(&mut e, "環境変数", |e| text(e) == "v1!");
    }
}

// ---------------------------------------------------------------------------
// 埋め込みの端末（M-x vterm）
// ---------------------------------------------------------------------------

/// PTY を使わない端末を出したエディタ（ウィンドウは 20 桁 × 5 行）
fn vterm_ed() -> (Editor, u32) {
    let mut e = ed("scratch");
    e.resize(1, 20, 7);
    let b = e.vterm_test_open(1, crate::vterm::Session::detached(20, 5, 1000));
    (e, b)
}

fn vterm_feed(e: &mut Editor, b: u32, s: &str) {
    e.vterm_session(b).unwrap().feed(s.as_bytes());
    e.vterm_refresh(b);
}

#[test]
fn vterm_のアプリが付けたリンクを伝え_コピーモードで開く() {
    let t = Tmp::new("vterm-link");
    std::fs::write(t.path("a.txt"), "1\n2\n3\n").unwrap();
    // Windows では file:///C:/…
    let path = t.path("a.txt").display().to_string().replace('\\', "/");
    let file = format!("file:///{}#2", path.trim_start_matches('/'));
    let link = |u: &str, s: &str| format!("\x1b]8;;{u}\x1b\\{s}\x1b]8;;\x1b\\");
    let (mut e, b) = vterm_ed();
    e.ext_start_now(vec![]);
    // 幅 20 で折り返すリンク、ほかの種類のリンク
    let long = "x".repeat(25);
    vterm_feed(
        &mut e,
        b,
        &format!("{}\r\n{} {}", link("https://a.b/日", &long), link(&file, "a.txt"), link("javascript:x", "js")),
    );
    let shown = |e: &mut Editor| -> Vec<(String, String)> {
        e.views.get_mut(&1).unwrap().last = None;
        let spans = e.render(1).unwrap().0.into_iter().flatten();
        spans.filter_map(|s| Some((s.text, s.link?))).collect()
    };
    let web = "https://a.b/%E6%97%A5".to_string();
    let want = [(long[..20].to_string(), web.clone()), (long[20..].to_string(), web)];
    assert_eq!(shown(&mut e), want, "http などだけを伝える");
    // コピーモードでも伝え、行き先を見せて、開く
    keys(&mut e, "C-c C-t");
    assert_eq!(shown(&mut e), want);
    keys(&mut e, "M-< TAB");
    assert_eq!(echo(&e), file);
    assert_eq!(e.buffer_links(b).len(), 3, "折り返したリンクは 1 つ");
    keys(&mut e, "TAB RET");
    assert!(echo(&e).contains("http、https、mailto"), "{}", echo(&e));
    keys(&mut e, "S-TAB RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("a.txt", (1, 0)));
    keys(&mut e, "M-,");
    assert_eq!(e.views[&1].buf, b);
    e.views.get_mut(&1).unwrap().settings.hyperlinks = false;
    assert_eq!(shown(&mut e), []);
}

fn vterm_sent(e: &Editor, b: u32) -> String {
    let s = e.vterm_session(b).unwrap();
    String::from_utf8(std::mem::take(&mut s.info.lock().unwrap().sent)).unwrap()
}

#[test]
fn vterm_のアプリの画像を出す() {
    use syake_protocol::msg::ImageCaps;
    let spans = |rows: &[(u16, syake_protocol::msg::Row)]| -> Vec<(u16, u8, u8, usize)> {
        let it = rows.iter().flat_map(|(y, r)| r.iter().map(move |s| (*y, s)));
        let it = it.filter(|(_, s)| s.style == style::IMAGE || s.style == style::IMAGE_DIRECT);
        it.map(|(y, s)| (y, s.style, s.face, s.text.matches('\u{10EEEE}').count())).collect()
    };
    let show = |e: &mut Editor, b: u32, rgb: &str| {
        let px = rgb.repeat(16 * 32);
        vterm_feed(e, b, &format!("\x1b[1;1H\x1b_Ga=T,i=5,f=24,s=16,v=32,C=1,q=2;{px}\x1b\\"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        e.vterm_refresh(b);
    };
    let (mut e, b) = vterm_ed();
    // 画像を出せない端末なら、アプリに使わせない
    e.vterm_tick(std::time::Instant::now());
    show(&mut e, b, "/wAA");
    assert!(spans(&e.frame(1).unwrap().rows).is_empty());
    assert!(e.take_image_msgs(1).is_empty());

    e.views.get_mut(&1).unwrap().term.image = ImageCaps { placeholder: true, direct: false, cell: (8, 16) };
    e.vterm_tick(std::time::Instant::now());
    show(&mut e, b, "/wAA");
    let f = e.frame(1).unwrap();
    assert_eq!(spans(&f.rows), [(0, style::IMAGE, 1, 2), (1, style::IMAGE, 1, 2)]);
    let msgs = e.take_image_msgs(1);
    assert!(matches!(msgs.as_slice(), [ImageMsg::Data { id: 1, cols: 2, rows: 2, direct: false, .. }]), "{msgs:?}");
    // 別の画像に差し替えると、前のものを消し、ID を変えて描き直す
    show(&mut e, b, "AAD/");
    let f = e.frame(1).unwrap();
    assert_eq!(spans(&f.rows), [(0, style::IMAGE, 2, 2), (1, style::IMAGE, 2, 2)]);
    let msgs = e.take_image_msgs(1);
    assert!(matches!(msgs.as_slice(), [ImageMsg::Data { id: 2, .. }, ImageMsg::Delete(1)]), "{msgs:?}");
    // その場に置く端末
    e.global.markdown_preview_images = "direct".into();
    e.views.get_mut(&1).unwrap().echo = "x".into();
    assert!(e.render(1).unwrap().0[0].iter().any(|s| s.style == style::IMAGE_DIRECT));
    e.take_image_msgs(1);
    // 端末の画面をそのまま描いていなければ（コピーモード）出さない
    mx(&mut e, "vterm-copy-mode");
    e.frame(1);
    assert!(matches!(e.take_image_msgs(1).as_slice(), [ImageMsg::Delete(_)]));
    // 設定で切る
    mx(&mut e, "vterm-copy-mode-done");
    e.global.terminal_images = false;
    e.vterm_tick(std::time::Instant::now());
    show(&mut e, b, "/wAA");
    e.frame(1);
    assert!(e.take_image_msgs(1).is_empty());
}

#[test]
fn vterm_の画面をそのまま描き_キーを送る() {
    let (mut e, b) = vterm_ed();
    vterm_feed(&mut e, b, "\x1b[31mred\x1b[0m\r\n\r\n$ ab\x1b[1;2H");
    let (rows, cursor) = e.render(1).unwrap();
    assert_eq!(rows[0][0].text, "red");
    assert_eq!(rows[0][0].attr.unwrap().fg, Some(syake_protocol::msg::Rgb::Index(1)));
    assert_eq!(rows[2][0].text, "$ ab");
    assert_eq!(cursor, (1, 0));
    assert_eq!(text(&e), "red\n\n$ ab");
    assert_eq!(e.point(1), 1, "ポイントは端末のカーソルの位置");
    // ふつうのキー、制御文字、ESC、C-g は端末へ
    typing(&mut e, 1, "ls\n");
    keys(&mut e, "C-a C-n C-y M-y ESC <up> C-/ <f5>");
    e.keyboard_quit(1);
    assert_eq!(vterm_sent(&e, b), "ls\r\x01\x0e\x19\x1by\x1b\x1b[A\x1f\x1b[15~\x07");
    // C-c に続けて送る。未定義のものは送らない
    keys(&mut e, "C-c C-c C-c C-z C-c C-x C-c C-q C-x");
    assert_eq!(vterm_sent(&e, b), "\x03\x1a\x18\x18");
    // C-x、M-x などはエディタへ。取りやめの C-g は送らない
    keys(&mut e, "C-x");
    e.keyboard_quit(1);
    keys(&mut e, "M-x");
    assert!(e.views[&1].mini.is_some());
    e.keyboard_quit(1);
    keys(&mut e, "C-u 3");
    e.keyboard_quit(1);
    assert_eq!(vterm_sent(&e, b), "");
    // Shift の付いたキー
    e.key_shift(1, 0, &KeyEv::plain(Key::Right), true);
    assert_eq!(vterm_sent(&e, b), "\x1b[1;2C");
    keys(&mut e, "C-h k C-n");
    assert_eq!(echo(&e), "C-n は端末に送る");
    assert_eq!(vterm_sent(&e, b), "");
}

#[test]
fn vterm_の_char_モードはすべてのキーを送る() {
    use syake_protocol::msg::{CursorLook, KeyMode};
    let (mut e, b) = vterm_ed();
    assert_eq!(e.frame(1).unwrap().keys, KeyMode::Term);
    keys(&mut e, "C-c M-d");
    assert_eq!(e.frame(1).unwrap().keys, KeyMode::TermRaw);
    keys(&mut e, "C-x C-c M-x C-g C-u");
    assert_eq!(vterm_sent(&e, b), "\x18\x03\x1bx\x07\x15");
    keys(&mut e, "M-RET");
    assert_eq!(e.frame(1).unwrap().keys, KeyMode::Term);
    assert_eq!(vterm_sent(&e, b), "");
    // カーソルの見せ方だけが変わっても、フレームを送る
    vterm_feed(&mut e, b, "\x1b[6 q");
    assert_eq!(e.frame(1).unwrap().look, CursorLook::Bar);
    vterm_feed(&mut e, b, "\x1b[?25l");
    assert_eq!(e.frame(1).unwrap().look, CursorLook::Hidden);
    // ミニバッファにいる間は、エディタのもの
    keys(&mut e, "M-x");
    let f = e.frame(1).unwrap();
    assert_eq!((f.look, f.keys), (CursorLook::Default, KeyMode::Editor));
}

#[test]
fn vterm_のスクロールバックは論理行で持ち_コピーモードで写す() {
    let (mut e, b) = vterm_ed();
    let long = "0123456789".repeat(3);
    vterm_feed(&mut e, b, &format!("a\r\n{long}\r\n\x1b[32mc\x1b[0m\r\nd\r\ne\r\n$ "));
    assert_eq!(text(&e), format!("a\n{long}\nc\nd\ne\n$ "));
    let live = screen_trim(&mut e);
    assert_eq!(live[..5], ["0123456789", "c", "d", "e", "$"]);
    // コピーモードに入っても、画面は変わらない（折り返しに \\ を出さない）
    keys(&mut e, "C-c C-t");
    assert_eq!(screen_trim(&mut e)[..5], live[..5]);
    assert_eq!(e.vterm_label(b).unwrap(), "  (VTerm:copy)");
    // 止めている間は、写さない
    vterm_feed(&mut e, b, "x\r\ny");
    assert!(text(&e).ends_with("e\n$ "));
    keys(&mut e, "M-<");
    assert_eq!(screen_trim(&mut e)[..4], ["a", "01234567890123456789", "0123456789", "c"]);
    let (rows, _) = e.render(1).unwrap();
    assert_eq!(rows[3][0].attr.unwrap().fg, Some(syake_protocol::msg::Rgb::Index(2)), "色も残る");
    // 折り返した行は、改行なしで写る。写したら端末に戻る
    keys(&mut e, "C-n C-a C-SPC C-e M-w");
    assert_eq!(e.kill_ring[0], long);
    assert!(text(&e).ends_with("$ x\ny"));
    assert_eq!(vterm_sent(&e, b), "");
    assert_eq!(e.point(1), text(&e).len());
    // q で戻る。文字を打てば、戻って送る
    keys(&mut e, "C-c C-k q");
    assert_eq!(vterm_sent(&e, b), "");
    keys(&mut e, "C-c C-k z");
    assert_eq!(vterm_sent(&e, b), "z");
    assert!(e.vterm_live(b));
    // 端末の中でポイントを動かすコマンド（C-x h）は、コピーモードに入る
    keys(&mut e, "C-x h");
    assert!(!e.vterm_live(b));
    assert!(e.cur(1).mark_active);
}

#[test]
fn vterm_のスクロールとマウス() {
    use syake_protocol::msg::MouseKind::*;
    let (mut e, b) = vterm_ed();
    let lines: Vec<String> = (1..=20).map(|i| format!("l{i}")).collect();
    vterm_feed(&mut e, b, &lines.join("\r\n"));
    assert_eq!(screen_trim(&mut e)[0], "l16");
    // ホイールで前へ: 止まって、先へ戻りきると端末に戻る
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Up), 0, 0);
    assert!(!e.vterm_live(b));
    assert_eq!(screen_trim(&mut e)[0], "l13");
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Down), 0, 0);
    assert!(e.vterm_live(b));
    assert_eq!(screen_trim(&mut e)[0], "l16");
    e.key_shift(1, 0, &KeyEv::plain(Key::PageUp), true);
    assert!(!e.vterm_live(b));
    keys(&mut e, "q");
    // 押しただけでは止まらない。動かすとリージョンになる
    click(&mut e, Down, 1, 1);
    click(&mut e, Up, 1, 1);
    assert!(e.vterm_live(b));
    click(&mut e, Down, 1, 1);
    click(&mut e, Drag, 2, 2);
    click(&mut e, Up, 2, 2);
    assert!(!e.vterm_live(b));
    keys(&mut e, "M-w");
    assert_eq!(e.kill_ring[0], "17\nl1");
    assert_eq!(vterm_sent(&e, b), "");
    // マウスの報告を使うアプリには、送る
    vterm_feed(&mut e, b, "\x1b[?1002h\x1b[?1006h");
    click(&mut e, Down, 1, 1);
    click(&mut e, Drag, 2, 2);
    click(&mut e, Up, 2, 2);
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Up), 0, 0);
    assert_eq!(vterm_sent(&e, b), "\x1b[<0;2;2M\x1b[<32;3;3M\x1b[<0;3;3m\x1b[<64;1;1M");
    // 全画面のアプリのホイールは、矢印
    vterm_feed(&mut e, b, "\x1b[?1002l\x1b[?1049h");
    click(&mut e, Wheel(syake_protocol::msg::Wheel::Down), 0, 0);
    assert_eq!(vterm_sent(&e, b), "\x1b[B\x1b[B\x1b[B");
}

#[test]
fn vterm_に貼り付ける() {
    let (mut e, b) = vterm_ed();
    vterm_feed(&mut e, b, "\x1b[?2004h");
    e.kill_new(None, "one\ntwo".into());
    keys(&mut e, "C-c C-y");
    assert_eq!(vterm_sent(&e, b), "\x1b[200~one\rtwo\x1b[201~");
    e.paste(1, 0, "x\ny");
    assert_eq!(vterm_sent(&e, b), "\x1b[200~x\ry\x1b[201~");
    // アプリがクリップボードに書いた（OSC 52）
    vterm_feed(&mut e, b, "\x1b]52;c;Y2xpcA==\x07");
    assert_eq!(e.kill_ring[0], "clip");
    // 端末でなければ、打ったものとして入れる
    keys(&mut e, "C-x b");
    typing(&mut e, 1, "*scratch*\n");
    keys(&mut e, "M->");
    e.paste(1, 0, " p\nq");
    assert!(text(&e).ends_with(" p\nq"));
}

#[test]
fn vterm_のプロンプトの間を移り_出力を写す() {
    let (mut e, b) = vterm_ed();
    let cmd = |c: &str, out: &str| format!("{PROMPT}{c}\r\n\x1b]133;C\x07{out}\x1b]133;D;0\x07");
    vterm_feed(&mut e, b, &format!("{}{}{PROMPT}", cmd("one", "1\r\n"), cmd("two", "2\r\n22\r\n")));
    assert_eq!(text(&e), "$ one\n1\n$ two\n2\n22\n$ ");
    keys(&mut e, "C-c C-o");
    assert_eq!(e.kill_ring[0], "2\n22\n");
    assert!(e.vterm_live(b));
    keys(&mut e, "C-c C-p");
    assert_eq!(lc(&e), (2, 2));
    keys(&mut e, "C-c C-p");
    assert_eq!(lc(&e), (0, 2));
    keys(&mut e, "C-c C-p");
    assert_eq!(echo(&e), "最初のプロンプト");
    keys(&mut e, "C-c C-n");
    assert_eq!(lc(&e), (2, 2));
    // 動いている途中のコマンドの出力
    keys(&mut e, "C-c C-j");
    vterm_feed(&mut e, b, "sleep\r\n\x1b]133;C\x07so far");
    keys(&mut e, "C-c C-o");
    assert_eq!(e.kill_ring[0], "so far");
}

#[test]
fn vterm_の_emacs_モードは写し続け_ポイントを動かさない() {
    let (mut e, b) = vterm_ed();
    vterm_feed(&mut e, b, "one\r\ntwo\r\n$ ");
    keys(&mut e, "C-c C-e C-p");
    assert_eq!(lc(&e), (1, 2));
    vterm_feed(&mut e, b, "x\r\n3\r\n4\r\n5\r\n6");
    assert_eq!(text(&e), "one\ntwo\n$ x\n3\n4\n5\n6");
    assert_eq!(lc(&e), (1, 2));
    typing(&mut e, 1, "q");
    assert!(echo(&e).contains("読み取り専用"));
    assert_eq!(vterm_sent(&e, b), "");
    // 拡張などがバッファを変えても、壊れない
    e.bufs.get_mut(&b).unwrap().buf.edit(0..4, "");
    vterm_feed(&mut e, b, "\r\n7");
    assert!(text(&e).starts_with("two\n"));
    keys(&mut e, "C-c C-j");
    assert!(e.vterm_live(b));
    screen(&mut e);
}

#[test]
fn vterm_の行の上限と消去と代替画面() {
    let (mut e, b) = vterm_ed();
    e.global.terminal_scrollback = 100;
    for i in 0..300 {
        vterm_feed(&mut e, b, &format!("n{i}\r\n"));
    }
    assert!((100..=116).contains(&e.bufs[&b].buf.line_count()), "{}", e.bufs[&b].buf.line_count());
    assert!(text(&e).ends_with("n299\n"));
    assert_eq!(screen_trim(&mut e)[..5], ["n296", "n297", "n298", "n299", ""]);
    keys(&mut e, "C-c M-l");
    assert_eq!(vterm_sent(&e, b), "\x0c");
    assert_eq!(text(&e), "n296\nn297\nn298\nn299\n", "画面はアプリが描き直す");
    // 代替画面の間は、その画面が見える。戻れば元のまま
    vterm_feed(&mut e, b, "\x1b[?1049h\x1b[Hvim");
    assert!(text(&e).starts_with("vim"));
    vterm_feed(&mut e, b, "\x1b[?1049l");
    assert_eq!(text(&e), "n296\nn297\nn298\nn299\n");
}

#[test]
fn vterm_は低いウィンドウではカーソルの行を見せ_大きさを合わせる() {
    let (mut e, b) = vterm_ed();
    vterm_feed(&mut e, b, "1\r\n2\r\n3\r\n4\r\n5");
    keys(&mut e, "C-x 2");
    assert_eq!(screen_trim(&mut e)[..2], ["4", "5"], "低いウィンドウでは、カーソルの行まで");
    e.vterm_tick(std::time::Instant::now());
    let (w, h) = e.vterm_session(b).unwrap().size();
    assert_eq!((w as usize, h as usize), (20, e.views[&1].text_rows()));
    keys(&mut e, "C-x 1 C-x 3");
    e.vterm_tick(std::time::Instant::now());
    let r = e.views[&1].win_rect();
    assert_eq!(e.vterm_session(b).unwrap().size().0 as usize, r.w);
    assert!(text(&e).starts_with("1\n2\n3\n4\n5"));
}

#[test]
fn vterm_のバッファを閉じるときは尋ねる() {
    let (mut e, b) = vterm_ed();
    vterm_feed(&mut e, b, "\x1b]2;my title\x07\x1b]7;file:///tmp\x07");
    assert!(mode_line(&mut e).contains("(VTerm my title)"));
    #[cfg(unix)]
    assert_eq!(e.default_directory(1), PathBuf::from("/tmp"));
    keys(&mut e, "C-x k RET");
    assert!(e.views[&1].mini.is_some());
    typing(&mut e, 1, "y");
    assert!(!e.bufs.contains_key(&b));
}

#[cfg(unix)]
fn vterm_wait(e: &mut Editor, what: &str, cond: impl Fn(&Editor) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cond(e) {
        assert!(std::time::Instant::now() < until, "{what}: {} / {}", text(e), echo(e));
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.poll_vterm();
        e.vterm_tick(std::time::Instant::now());
        e.poll_ext();
    }
}

#[cfg(unix)]
#[test]
fn vterm_でシェルを選んで動かす() {
    let (mut e, t) = ext_ed(
        "",
        "(define log '()) (add-hook! 'terminal-exit (lambda (b c) (message (string-append \"exit \" (number->string c)))))",
    );
    ext_wait(&mut e);
    e.resize(1, 60, 12);
    e.comint_files = t.path("si");
    e.comint_env = vec![("HOME".into(), Some(t.0.clone().into())), ("ENV".into(), None)];
    for (d, l) in [
        (&mut e.global.terminal_macos_shell, &mut e.global.terminal_macos_shells),
        (&mut e.global.terminal_linux_shell, &mut e.global.terminal_linux_shells),
    ] {
        *d = "/bin/sh".into();
        *l = vec!["/bin/bash --norc".into(), "/bin/sh".into()];
    }
    // C-u 無し: 既定のシェル
    mx(&mut e, "vterm");
    assert_eq!(e.cur(1).name, "*vterm*");
    let b = e.views[&1].buf;
    assert_eq!(e.vterm_command_line(b).unwrap(), "/bin/sh");
    typing(&mut e, 1, "echo $((40+2))\n");
    // シェルの起動より先に打った文字が届くと、エコーの後にプロンプトが出て「$ 42」になる
    vterm_wait(&mut e, "出力", |e| text(e).lines().any(|l| l == "42" || l.ends_with(" 42")));
    // もう一度なら、同じものを表示する
    keys(&mut e, "C-x b RET");
    assert_ne!(e.views[&1].buf, b);
    mx(&mut e, "vterm");
    assert_eq!(e.views[&1].buf, b);
    // C-u: 候補から選んで、新しいもの。RET だけなら既定
    keys(&mut e, "C-u");
    mx(&mut e, "vterm");
    let m = e.views[&1].mini.as_ref().unwrap_or_else(|| panic!("シェルを尋ねる: {}", echo(&e)));
    let c = m.comp.as_ref().expect("候補");
    assert_eq!(c.shown.len(), 2);
    typing(&mut e, 1, "bash");
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "*vterm*<2>");
    let b2 = e.views[&1].buf;
    assert_eq!(e.vterm_command_line(b2).unwrap(), "/bin/bash --norc");
    keys(&mut e, "C-u");
    mx(&mut e, "vterm");
    keys(&mut e, "RET");
    let b3 = e.views[&1].buf;
    assert_eq!(e.vterm_command_line(b3).unwrap(), "/bin/sh");
    // 終わると閉じる（フックも動く）
    typing(&mut e, 1, "exit\n");
    vterm_wait(&mut e, "終わる", |e| !e.bufs.contains_key(&b3));
    assert!(e.bufs.values().any(|x| x.name == "*Messages*" && x.buf.text().contains("exit 0")));
    // vterm-run は、終わっても残す
    mx(&mut e, "vterm-run");
    typing(&mut e, 1, "/bin/echo \"a  b\"\n");
    vterm_wait(&mut e, "残す", |e| text(e).contains("終了した"));
    assert!(text(&e).starts_with("a  b\n"), "{}", text(&e));
    keys(&mut e, "q");
    e.vterm_shutdown();
}

#[cfg(unix)]
#[test]
fn vterm_のシェル統合_ログインの_zsh_と_bash() {
    for (sh, rc) in [("zsh -l", ".zprofile"), ("bash -l", ".bash_profile")] {
        let program = sh.split(' ').next().unwrap();
        if crate::comint::find_in_path(program).is_none() {
            continue;
        }
        let t = Tmp::new(&format!("vterm-{program}"));
        std::fs::write(t.path(rc), "FROM_PROFILE=yes\n").unwrap();
        std::fs::write(t.path(".zshrc"), "PS1='%# '\n").unwrap();
        let mut e = ed("");
        e.resize(1, 60, 12);
        e.comint_files = t.path("si");
        e.comint_env = vec![("HOME".into(), Some(t.0.clone().into())), ("ZDOTDIR".into(), None)];
        if program == "zsh" {
            // 利用者の ZDOTDIR（統合が、元の場所として読む）
            e.comint_env = vec![
                ("HOME".into(), Some(t.0.clone().into())),
                ("SYAKE_USER_ZDOTDIR".into(), Some(t.0.clone().into())),
            ];
        }
        let b = e.vterm_open(1, "*vterm*", &crate::vterm::split_command(sh), Some(t.0.clone()), None).unwrap();
        vterm_wait(&mut e, &format!("プロンプト {sh}"), |e| !text(e).trim().is_empty());
        typing(&mut e, 1, "echo \"[$FROM_PROFILE]\"; mkdir -p sub; cd sub; pwd\n");
        vterm_wait(&mut e, "ディレクトリ", |e| e.vterm_dir(b).is_some_and(|d| d.ends_with("sub")));
        assert!(text(&e).contains("\n[yes]\n"), "{sh}: {}", text(&e));
        vterm_wait(&mut e, "直前の出力", |e| e.poll_ready_for_test(b));
        keys(&mut e, "C-c C-o");
        assert!(e.kill_ring.first().is_some_and(|k| k.starts_with("[yes]\n")), "{sh}: {:?}", echo(&e));
        e.vterm_shutdown();
    }
}

#[test]
fn m_x_に付けた数引数は_選んだコマンドに渡る() {
    let (mut e, _t) = ext_ed(
        "abcdefghij\n",
        r#"(define-command! "my-arg" "x" (lambda () (message (if (prefix-arg) (number->string (prefix-arg)) "none"))))"#,
    );
    keys(&mut e, "C-u M-x");
    assert_eq!(e.views[&1].mini.as_ref().unwrap().prompt, "C-u M-x ");
    typing(&mut e, 1, "forward-char\n");
    assert_eq!(lc(&e), (0, 4));
    keys(&mut e, "M-3");
    mx(&mut e, "my-arg");
    assert_eq!(echo(&e), "3");
    // 取りやめた後の M-x には残らない
    keys(&mut e, "C-u M-x");
    e.keyboard_quit(1);
    mx(&mut e, "my-arg");
    assert_eq!(echo(&e), "none");
}

#[test]
fn 拡張の_find_file_は相対パスとチルダを絶対パスにする() {
    let (mut e, t) = ext_ed("", "");
    std::fs::create_dir(t.path("sub")).unwrap();
    std::fs::write(t.path("sub").join("a.txt"), "a").unwrap();
    std::fs::write(t.path("sub").join("b.txt"), "b").unwrap();
    // 相対パスは、いまのウィンドウのフォルダから
    open(&mut e, &t.path("sub").join("a.txt"));
    eval(&mut e, r#"(find-file! "b.txt")"#);
    assert_eq!(text(&e), "b");
    assert_eq!(e.cur(1).file.as_ref().unwrap().path, t.path("sub").join("b.txt"));
    assert_eq!(e.default_directory(1), t.path("sub"));
    // 絶対パスはそのまま。もう開いているファイルなら、同じバッファを出す
    let n = e.bufs.len();
    eval(&mut e, &format!("(find-file! {:?})", t.path("sub").join("a.txt").display().to_string()));
    assert_eq!((text(&e).as_str(), e.bufs.len()), ("a", n));
    // ~ はホーム（無いファイルなので、開くだけで何も書かない）
    eval(&mut e, r#"(find-file! "~/syake-test-no-such-file.txt")"#);
    let home = std::env::home_dir().unwrap();
    assert_eq!(e.cur(1).file.as_ref().unwrap().path, home.join("syake-test-no-such-file.txt"));
}

/// 関数の一覧（docs/extend/functions.adoc）が、作ってあるものと合っているか。関数、フック、色、モードラインの
/// 要素、言語を足したり消したりしたら、文書も直す
#[test]
fn 関数の一覧の文書が作ってあるものと合っている() {
    const DOC: &str = include_str!("../../../../docs/extend/functions.adoc");
    let find = |re: &str, s: &str| -> std::collections::BTreeSet<String> {
        regex::Regex::new(re).unwrap().captures_iter(s).map(|c| c[1].to_string()).collect()
    };
    // 作ってあるもの: Rust で登録したもの（末尾が * のものは、包む関数の内側）と、Scheme で書いたもの
    let src = include_str!("ext.rs");
    let mut have = find(r#"register_(?:fn|type::<\w+>)\(\s*"([^"]+)""#, src);
    have.extend(find(r#"\("([a-z-]+)", (?:false|true|Bias::\w+)\)"#, src));
    have.extend(find(r"(?m)^\(define(?:-syntax)? \(?([^\s()]+)", src));
    have.retain(|n| !n.ends_with('*') && !["minibuffer-option", "grep-options"].contains(&n.as_str()));
    // 文書の表の「関数」の列にあるもの
    let doc = find(r"(?m)^\|?`\+\(([^\s()]+)[^`]*\+`(?: \+)?$", DOC);
    assert_eq!(have.difference(&doc).collect::<Vec<_>>(), Vec::<&String>::new(), "文書に無い");
    assert_eq!(doc.difference(&have).collect::<Vec<_>>(), Vec::<&String>::new(), "文書にだけある");
    assert!(have.len() > 200, "{}", have.len());

    let words = |s: &str| s.split(", ").map(str::to_string).collect::<Vec<_>>();
    for h in super::ext::HOOKS {
        assert!(DOC.contains(&format!("\n|`{h}` |")), "フック {h} が文書に無い");
    }
    for f in words(super::ext::FACE_NAMES) {
        assert!(DOC.contains(&format!("`'{f}`")), "色 {f} が文書に無い");
    }
    for m in words(super::ext::ML_ELEMENTS) {
        assert!(DOC.contains(&format!("`{m}`")), "モードラインの要素 {m} が文書に無い");
    }
    for l in crate::syntax::LANGS {
        assert!(DOC.contains(&format!("`{}`", l.name)), "言語 {} が文書に無い", l.name);
    }
}

// --- 画面の言語（docs/internals/messages.adoc）

fn has_japanese(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{3000}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}'))
}

/// 同梱の拡張のコマンド（読む前の、autoload の分と、読んだ後のもの）、モード、設定の説明の原文
fn bundled_docs() -> Vec<String> {
    let (mut e, _t) = ext_ed("", "");
    let mut docs: Vec<String> = Vec::new();
    syake_i18n::with(Default::default(), || {
        docs.extend(e.ext_command_names().into_iter().map(|(_, d)| d));
        for (m, _) in super::ext::BUNDLED {
            eval(&mut e, &format!("(require \"{m}\")"));
        }
        docs.extend(e.ext_command_names().into_iter().map(|(_, d)| d));
    });
    // モードの説明と、設定（option）の説明
    docs.extend(e.ext.mode_docs());
    docs
}

#[test]
fn コマンドの説明は英語で書いてあり_日本語の訳がそろっている() {
    let ja = syake_i18n::Catalog::load(syake_i18n::Lang::Ja, None).0;
    syake_i18n::set_in_thread(ja.clone());
    let names: std::collections::BTreeSet<&str> = Cmd::ALL.iter().map(|c| c.name()).collect();
    assert_eq!(ja.command_names().collect::<std::collections::BTreeSet<_>>(), names, "訳とコマンドが合わない");
    for c in Cmd::ALL {
        let en = syake_i18n::with(Default::default(), || c.doc());
        assert!(!has_japanese(&en), "{}: {en}", c.name());
        assert!(has_japanese(&c.doc()), "{}: {}", c.name(), c.doc());
    }
    let docs = bundled_docs();
    assert!(docs.len() > 150, "{}", docs.len());
    let japanese: Vec<&String> = docs.iter().filter(|d| has_japanese(d)).collect();
    assert_eq!(japanese, Vec::<&String>::new(), "英語にしていない");
    let sources = docs.iter().map(|d| d.strip_prefix("Toggle the mode: ").unwrap_or(d));
    let missing: Vec<&str> = sources.filter(|d| !has_japanese(&syake_i18n::text(d))).collect();
    assert_eq!(missing, Vec::<&str>::new(), "messages/ja.toml に訳が無い");
}

/// 見せるときに訳す表（設定、色の項目、文字コード、モードの項目）の説明にも、訳がある
#[test]
fn 表の説明は英語で書いてあり_訳がある() {
    let ja = syake_i18n::Catalog::load(syake_i18n::Lang::Ja, None).0;
    let have: std::collections::BTreeSet<&str> = ja.sources().collect();
    let faces = crate::theme::SYNTAX.iter().chain(crate::theme::UI).map(|(.., d)| *d);
    let codings = crate::file::CODINGS.iter().map(|(_, d)| *d);
    let settings = crate::config::SCHEMA.iter().map(|s| s.doc);
    let docs = settings.chain(faces).chain(codings).chain(super::ext::MODE_CLAUSES.iter().map(|(_, d)| *d));
    let bad: Vec<&str> =
        docs.filter(|d| has_japanese(d) || !(have.contains(d) || matches!(*d, "EUC-JP" | "UTF-8"))).collect();
    assert_eq!(bad, Vec::<&str>::new());
}

/// 言語が英語なら、よく使う知らせに日本語が出ない
#[test]
fn 英語では知らせに日本語が混ざらない() {
    syake_i18n::with(Default::default(), || {
        let mut e = ed("fn main() {}\n");
        // エディタを作ると、テストの言語（日本語）になるので、英語に戻す
        syake_i18n::set_in_thread(Default::default());
        for k in [
            "C-y",
            "M-y",
            "C-f",
            "C-b",
            "C-v",
            "M-v",
            "C-SPC",
            "C-w",
            "C-/",
            "C-x o",
            "C-x 0",
            "C-x C-s",
            "C-c C-d",
            "C-x v l",
            "C-x v g",
            "C-x C-d",
            "M-.",
            "C-M-i",
            "C-x e",
            "C-x )",
            "C-s z z RET",
            "C-h k C-k",
            "C-h c C-z",
            "C-x C-q",
            "C-g",
        ] {
            keys(&mut e, k);
            assert!(!has_japanese(&echo(&e)), "{k}: {}", echo(&e));
        }
    });
}

/// 言語が英語なら、同梱の拡張のバッファにも日本語が出ない
#[test]
fn 英語では拡張のバッファに日本語が混ざらない() {
    let (mut e, _t) = ext_ed("one\ntwo\n", "");
    syake_i18n::with(Default::default(), || {
        for name in ["calendar", "describe-mode", "list-buffers", "describe-bindings"] {
            mx(&mut e, name);
            let bufs: Vec<u32> = e.bufs.iter().filter(|(_, b)| b.read_only).map(|(id, _)| *id).collect();
            for b in bufs {
                let t = e.bufs[&b].buf.text();
                let bad = t.lines().find(|l| has_japanese(l) && !l.contains("syake-editor-test"));
                assert!(bad.is_none() || e.bufs[&b].name == "*Messages*", "{name}: {bad:?}");
            }
            assert!(!has_japanese(&echo(&e)), "{name}: {}", echo(&e));
        }
        assert_eq!(eval(&mut e, "(calendar-holiday-name 2027 1 1)"), "New Year's Day");
        assert_eq!(eval(&mut e, "(cadr (car (calendar-holidays 2027 5)))"), "Constitution Memorial Day");
    });
    assert_eq!(eval(&mut e, "(calendar-holiday-name 2027 1 1)"), "元日");
}

/// 訳を確かめるコード（`crates/*/src` と `scheme/`。テストだけのファイルは除く）
fn source_files() -> Vec<PathBuf> {
    const TEST_ONLY: &[&str] = &["tests.rs", "host_api.rs", "doc_tests.rs"];
    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs" || x == "scm")
                && !TEST_ONLY.contains(&p.file_name().unwrap().to_str().unwrap())
            {
                out.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut list = Vec::new();
    for e in std::fs::read_dir(root.join("crates")).unwrap().flatten().filter(|e| e.file_name() != "syake-i18n") {
        files(&e.path().join("src"), &mut list);
    }
    files(&root.join("scheme"), &mut list);
    list
}

/// コードの、日本語を含む文字列（行、中身）。注記と、訳さないもの（ログ、起きないはずのエラー、テスト）は除く
fn japanese_strings(src: &str, scheme: bool) -> Vec<(usize, String)> {
    const SKIP: &[&str] =
        &["log!", "expect", "panic!", "unreachable!", "assert!", "assert_eq!", "assert_ne!", "debug_assert!"];
    let b: Vec<char> = src.chars().collect();
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '!';
    let (mut i, mut line, mut out) = (0, 1, Vec::new());
    // 開いている括弧の、前の名前（関数かマクロ）
    let mut open: Vec<String> = Vec::new();
    while i < b.len() {
        let start = (i, line);
        match b[i] {
            '/' if !scheme && at(i + 1) == '/' => i += b[i..].iter().take_while(|c| **c != '\n').count(),
            ';' if scheme => i += b[i..].iter().take_while(|c| **c != '\n').count(),
            // 文字（'"' や '\'' など）。寿命の名前（'a）は飛ばさない
            '\'' if !scheme && at(i + 1) == '\\' => i += 3 + b[i + 3..].iter().take_while(|c| **c != '\'').count() + 1,
            '\'' if !scheme && at(i + 2) == '\'' => i += 3,
            '#' if scheme && at(i + 1) == '\\' => i += 3,
            '"' => {
                // r"…"、r#"…"#
                let hashes = b[..i].iter().rev().take_while(|c| **c == '#').count();
                let raw = !scheme && i > hashes && b[i - hashes - 1] == 'r';
                i += 1;
                while i < b.len() {
                    match b[i] {
                        '\\' if !raw => i += 1,
                        '"' if !raw || (1..=hashes).all(|n| at(i + n) == '#') => break,
                        _ => {}
                    }
                    i += 1;
                }
                let s: String = b[start.0 + 1..i.min(b.len())].iter().collect();
                line += s.matches('\n').count();
                i += 1;
                if has_japanese(&s) && !open.iter().any(|n| SKIP.contains(&n.as_str())) {
                    out.push((start.1, s));
                }
            }
            c => {
                match c {
                    '(' | '[' | '{' => {
                        let n = b[..i].iter().rev().take_while(|c| word(**c)).count();
                        open.push(b[i - n..i].iter().collect());
                    }
                    ')' | ']' | '}' => drop(open.pop()),
                    '\n' => line += 1,
                    _ => {}
                }
                i += 1;
            }
        }
    }
    out
}

#[test]
fn 日本語を含む文字列を探す() {
    let lines = |s: &str, scheme| japanese_strings(s, scheme).into_iter().map(|(l, s)| format!("{l}:{s}")).collect();
    let rs = "// \"注記\"\nf(\"あ\", '\"', '\\'', \"b\");\nlog!(\"い{}\", g(\"う\"));\nlet x: &'a str = r#\"え\"お\"#;\nok(\"か\").expect(\"き\")";
    let got: Vec<String> = lines(rs, false);
    assert_eq!(got, ["2:あ", "4:え\"お", "5:か"]);
    let got: Vec<String> = lines("; \"注記\"\n(f #\\\" \"あ\\\"い\")", true);
    assert_eq!(got, ["2:あ\\\"い"]);
}

/// 見せる文を日本語でコードに書いていない（英語で書いて `tr!` に渡し、訳を messages/ja.toml に置く）
#[test]
fn コードに日本語の文を書いていない() {
    // 文ではないもの: 行の始めと終わりに置かない文字の表、Steel のコード（注記が日本語）
    const DATA: &[&str] = &["NO_START", "NO_END", "PRELUDE", "WEEKDAYS_JA", "WEEKDAY_ENDS", "DAY_WORDS_JA"];
    // ログにだけ出すもの
    const LOG_ONLY: &[&str] = &["common.rs", "conpty.rs"];
    let test_mod = regex::Regex::new(r"\n#\[cfg\(test\)\]\n(?:#\[.*\]\n)?(?:pub\(crate\) )?mod \w+ \{").unwrap();
    let mut bad = Vec::new();
    for f in source_files() {
        let src = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        let name = f.file_name().unwrap().to_str().unwrap();
        if f.components().any(|c| c.as_os_str() == "syake-pty") && LOG_ONLY.contains(&name) {
            continue;
        }
        let code = test_mod.split(&src).next().unwrap();
        let all: Vec<&str> = code.lines().collect();
        for (l, s) in japanese_strings(code, name.ends_with(".scm")) {
            if !DATA.iter().any(|d| all[l - 1].contains(&format!("const {d}:"))) {
                bad.push(format!("{}:{l}: {}", f.display(), s.lines().next().unwrap_or_default()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// コードの `tr!("…")` と `(tr "…")` には訳があり、訳の左の文はどれもコードにある
#[test]
fn 訳の原文がコードと合っている() {
    let list = source_files();
    let mut code = String::new();
    for f in &list {
        for l in std::fs::read_to_string(f).unwrap().lines() {
            let t = l.trim_start();
            if !t.starts_with("//") && !t.starts_with(";;") {
                code.push_str(l);
                code.push('\n');
            }
        }
    }
    let ja = syake_i18n::Catalog::load(syake_i18n::Lang::Ja, None).0;
    let have: std::collections::BTreeSet<&str> = ja.sources().collect();
    let re = regex::Regex::new(r#"(?:\btr!\(|\(tr)\s*"((?:[^"\\]|\\.)*)""#).unwrap();
    let unescape = |s: &str| s.replace("\\\"", "\"").replace("\\n", "\n").replace("\\\\", "\\");
    let used: Vec<String> = re.captures_iter(&code).map(|c| unescape(&c[1])).collect();
    assert!(used.len() >= 3, "{used:?}");
    let missing: Vec<&String> = used.iter().filter(|s| !have.contains(s.as_str())).collect();
    assert_eq!(missing, Vec::<&String>::new(), "messages/ja.toml に訳が無い");
    let code = unescape(&code);
    let stale: Vec<&&str> = have.iter().filter(|s| !code.contains(&format!("\"{s}\""))).collect();
    assert_eq!(stale, Vec::<&&str>::new(), "messages/ja.toml にだけある（原文を変えた？）");
}

#[test]
fn 画面の言語を設定で切り替え_設定のフォルダの訳を重ねる() {
    let t = Tmp::new("lang");
    let (conf, user) = (t.path("config.toml"), t.path("messages/ja.toml"));
    std::fs::write(&conf, "").unwrap();
    let mut e = ed("");
    e.set_config_paths(vec![conf.clone()]);
    let key = |e: &mut Editor| {
        keys(e, "C-h k C-k");
        echo(e)
    };
    assert_eq!(key(&mut e), "C-k は kill-line: 行の末尾まで kill する");
    // 設定を変えると、すぐに変わる
    std::fs::write(&conf, "[display]\nlanguage = \"en\"\n").unwrap();
    e.check_config();
    assert!(key(&mut e).ends_with("kill-line: Kill to the end of the line"), "{}", echo(&e));
    // 設定のフォルダの訳を重ねる。書いていないものは、同梱のもの
    std::fs::write(&conf, "[display]\nlanguage = \"ja\"\n").unwrap();
    std::fs::create_dir_all(user.parent().unwrap()).unwrap();
    std::fs::write(&user, "[commands]\nkill-line = \"行の残りを切り取る\"\n").unwrap();
    e.check_config();
    assert!(key(&mut e).ends_with("kill-line: 行の残りを切り取る"), "{}", echo(&e));
    assert_eq!(Cmd::Undo.doc(), "1 まとまり戻す");
    // 訳のファイルだけを変えても、読み直す。壊れていれば知らせて、同梱のものだけにする
    std::fs::write(&user, "[text]\n\"{n} lines\" = \"{m} 行\"\n").unwrap();
    e.check_config();
    assert!(echo(&e).starts_with("訳のファイルを読めない: ") && echo(&e).contains("{m}"), "{}", echo(&e));
    assert_eq!(Cmd::KillLine.doc(), "行の末尾まで kill する");
    // 誤った値
    std::fs::write(&conf, "[display]\nlanguage = \"xx\"\n").unwrap();
    e.check_config();
    assert!(echo(&e).contains("display.language"), "{}", echo(&e));
}

#[test]
fn 拡張の文を訳す() {
    let hello = r#"(define-command! "my-hello" "Say hello" (lambda () (message (tr "Hello, {name}" 'name "A"))))"#;
    let (mut e, _t) = ext_ed("", hello);
    let ja = r#"
[text]
"Say hello" = "あいさつする"
"Hello, {name}" = "{name} さん、こんにちは"
"#;
    let file = std::env::temp_dir().join(format!("syake-tr-{}.toml", std::process::id()));
    std::fs::write(&file, ja).unwrap();
    assert_eq!(eval(&mut e, r#"(command-doc "my-hello")"#), "Say hello", "訳が無ければ原文");
    let (c, err) = syake_i18n::Catalog::load(syake_i18n::Lang::Ja, Some(&file));
    std::fs::remove_file(&file).unwrap();
    assert_eq!(err, None);
    syake_i18n::with(c, || {
        assert_eq!(eval(&mut e, r#"(command-doc "my-hello")"#), "あいさつする");
        mx(&mut e, "my-hello");
        assert_eq!(echo(&e), "A さん、こんにちは");
        assert_eq!(eval(&mut e, "(ui-language)"), "ja");
    });
    assert_eq!(eval(&mut e, r#"(tr "{n} of {total}" 'n 1 "total" 2.5)"#), "1 of 2.5");
    assert_eq!(eval(&mut e, r#"(tr "No arguments")"#), "No arguments");
    assert!(eval(&mut e, r#"(tr "{n}" 'n)"#).contains("name value"), "{}", echo(&e));
}

// ---------------------------------------------------------------------------
// プロジェクト全体の検索（C-x p g）
// ---------------------------------------------------------------------------

fn search_wait(e: &mut Editor) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while e.search_run.is_some() {
        assert!(std::time::Instant::now() < until, "検索が終わらない");
        std::thread::sleep(std::time::Duration::from_millis(2));
        e.poll_search();
    }
}

/// a.rs と sub/b.txt のあるプロジェクトで、a.rs を開いた状態
fn search_project(t: &Tmp) -> Editor {
    std::fs::create_dir_all(t.path("sub")).unwrap();
    std::fs::create_dir_all(t.path(".git")).unwrap();
    std::fs::write(t.path("a.rs"), "fn foo() {}\nlet x = Foo + foo;\n").unwrap();
    std::fs::write(t.path("sub/b.txt"), "  foo.bar\n  foo_bar\n").unwrap();
    let mut e = ed("");
    e.ext_start_now(vec![t.path("init.scm")]);
    e.resize(1, 80, 20);
    e.find_file(1, &t.path("a.rs"), false);
    e
}

/// 行 `lines` の、拡張が付けた色（文字、構文の色、スタイル）
fn styles(e: &Editor, lines: std::ops::Range<usize>) -> Vec<(String, u8, u8)> {
    let c = e.cur(1);
    let range = c.buf.line_start(lines.start)..c.buf.line_start(lines.end);
    let v = c.ext_faces.as_ref().unwrap().visible(&c.buf, range);
    v.into_iter().map(|(r, f, st, _)| (c.buf.slice(r), f, st)).collect()
}

#[test]
fn プロジェクトを検索して_移って_探し直す() {
    let t = Tmp::new("search-basic");
    let mut e = search_project(&t);
    // ポイントの語が既定。大文字が無ければ区別しない
    keys(&mut e, "M-f C-f C-x p g");
    assert!(echo_line(&mut e).contains("プロジェクトから検索（既定は foo）: "), "{}", echo_line(&mut e));
    keys(&mut e, "RET");
    search_wait(&mut e);
    assert_eq!(e.cur(1).name, "*search*");
    assert_eq!(
        text(&e),
        "検索: foo（5 件、2 ファイル）\na.rs\n  1:4: fn foo() {}\n  2:9: let x = Foo + foo;\nsub/b.txt\n  1:3: foo.bar\n  2:3: foo_bar\n"
    );
    assert_eq!(lc(&e), (2, 0), "最初の項目の行");
    assert!(echo(&e).contains("5 件見つかった"), "{}", echo(&e));
    // 一致とファイルの見出しに色が付く
    let at: Vec<_> = styles(&e, 0..4).into_iter().map(|s| s.0).collect();
    assert_eq!(at, ["a.rs", "foo", "Foo", "foo"]);
    // n で見せ、RET で移り、M-, で戻る
    keys(&mut e, "n RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("a.rs", (1, 8)));
    // 未保存の変更も、g で探し直すと出る（ポイントの行は保つ）
    keys(&mut e, "M-<");
    typing(&mut e, 1, "// foo\n");
    keys(&mut e, "C-x o g");
    search_wait(&mut e);
    assert_eq!(e.cur(1).name, "*search*");
    assert!(
        text(&e).starts_with("検索: foo（6 件、2 ファイル）\na.rs\n  1:4: // foo\n  2:4: fn foo() {}\n"),
        "{}",
        text(&e)
    );
    assert_eq!(lc(&e).0, 3);
    // q で閉じる
    keys(&mut e, "q");
    assert_ne!(e.cur(1).name, "*search*");
}

#[test]
fn 正規表現と範囲を指定して検索する() {
    let t = Tmp::new("search-regex");
    let mut e = search_project(&t);
    // 文字列では . はそのままの文字
    keys(&mut e, "C-x p g");
    typing(&mut e, 1, "foo.bar\n");
    search_wait(&mut e);
    assert!(text(&e).starts_with("検索: foo.bar（1 件、1 ファイル）"), "{}", text(&e));
    // M-r で正規表現に（打った文字は残る）
    keys(&mut e, "C-x 1 C-x p g");
    typing(&mut e, 1, "foo.b");
    keys(&mut e, "M-r");
    assert!(echo_line(&mut e).contains("正規表現"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "ar\n");
    search_wait(&mut e);
    assert!(text(&e).starts_with("正規表現の検索: foo.bar（2 件、1 ファイル）"), "{}", text(&e));
    // 誤った正規表現
    keys(&mut e, "C-x p g M-r");
    typing(&mut e, 1, "(\n");
    assert!(echo(&e).contains("正規表現"), "{}", echo(&e));
    // 範囲: 形とフォルダ
    for (files, want) in [
        ("*.rs", "（3 件、1 ファイル） 範囲: *.rs\na.rs\n"),
        ("sub", "（2 件、1 ファイル） 範囲: sub\nsub/b.txt\n"),
        ("sub *.rs", "（5 件、2 ファイル）"),
        ("!sub", "（3 件、1 ファイル）"),
    ] {
        keys(&mut e, "C-u C-x p g");
        typing(&mut e, 1, "foo\n");
        assert!(echo_line(&mut e).contains("探す範囲"), "{}", echo_line(&mut e));
        typing(&mut e, 1, &format!("{files}\n"));
        search_wait(&mut e);
        assert!(text(&e).contains(want), "{files}: {}", text(&e));
    }
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "a.rs");
    keys(&mut e, "C-u C-x p g");
    typing(&mut e, 1, "foo\n/nowhere-at-all\n");
    assert!(echo(&e).contains("フォルダではない"), "{}", echo(&e));
}

#[test]
fn 検索の途中でやめるか_ほかのことをしていれば_画面を変えない() {
    let t = Tmp::new("search-quit");
    let mut e = search_project(&t);
    let start = |e: &mut Editor| {
        keys(e, "C-x p g");
        typing(e, 1, "foo\n");
    };
    start(&mut e);
    keys(&mut e, "C-g");
    assert_eq!(echo(&e), "検索をやめた");
    assert!(e.search_run.is_none() && e.buffer_by_name("*search*").is_none());
    // ミニバッファを使っている
    start(&mut e);
    keys(&mut e, "M-x");
    search_wait(&mut e);
    assert!(e.views[&1].mini.is_some());
    assert_eq!(e.cur(1).name, "a.rs");
    assert!(e.buffer_by_name("*search*").is_some());
    keys(&mut e, "C-g");
    // ポイントを動かした
    start(&mut e);
    keys(&mut e, "C-n");
    search_wait(&mut e);
    assert_eq!(e.cur(1).name, "a.rs");
    assert!(echo(&e).contains("*search* に出した"), "{}", echo(&e));
    // 見つからない
    keys(&mut e, "C-x p g");
    typing(&mut e, 1, "zzz\n");
    search_wait(&mut e);
    assert_eq!((e.cur(1).name.as_str(), echo(&e).as_str()), ("a.rs", "zzz は見つからない"));
}

/// 検索を始めて、裏の検索は止める（途中の結果は、[`arrive`] で渡す）
fn search_by_hand(e: &mut Editor, text: &str) {
    keys(e, "C-x p g");
    typing(e, 1, &format!("{text}\n"));
    e.grep.cancel();
}

fn arrive(e: &mut Editor, files: &[(&str, &str)], searched: usize, end: bool) {
    let files = files.iter().map(|(name, text)| crate::grep::hits(name, text, "foo")).collect();
    e.search_arrived(crate::grep::Progress { files, searched, end: end.then(Default::default) });
}

#[test]
fn 検索の途中でも_見つかった分から一覧に足す() {
    let t = Tmp::new("search-stream");
    let mut e = search_project(&t);
    search_by_hand(&mut e, "foo");
    // 見つかるまでは、画面を変えない
    arrive(&mut e, &[], 10, false);
    assert_eq!(e.cur(1).name, "a.rs");
    assert!(e.buffer_by_name("*search*").is_none());
    arrive(&mut e, &[("m/b.txt", "foo\nx\nfoo 2")], 20, false);
    assert_eq!(e.cur(1).name, "*search*");
    assert_eq!(text(&e), "検索: foo（2 件、1 ファイル）  検索中… 20 ファイル\nm/b.txt\n  1:1: foo\n  3:1: foo 2\n");
    assert_eq!(lc(&e), (2, 0));
    // 前と後ろに足す。動かしていなければ、ポイントは最初の項目
    arrive(&mut e, &[("a.rs", "foo a"), ("m/a.txt", "foo ma"), ("z.txt", "foo z")], 30, false);
    let list = "a.rs\n  1:1: foo a\nm/a.txt\n  1:1: foo ma\nm/b.txt\n  1:1: foo\n  3:1: foo 2\nz.txt\n  1:1: foo z\n";
    assert_eq!(text(&e), format!("検索: foo（5 件、4 ファイル）  検索中… 30 ファイル\n{list}"));
    assert_eq!(lc(&e), (2, 0));
    // 色も合っている
    let of_line = |e: &Editor, l| styles(e, l..l + 1).into_iter().map(|s| s.0).collect::<Vec<_>>();
    assert_eq!((of_line(&e, 1), of_line(&e, 6)), (vec!["a.rs".to_string()], vec!["foo".to_string()]));
    // 動かした後は、その項目に留まる（桁も）。印も、その項目のまま
    keys(&mut e, "C-n C-n C-n C-n d C-p C-f C-f C-f");
    assert!(text(&e).contains("\nx 1:1: foo\n  3:1: foo 2\n"), "{}", text(&e));
    let at = |e: &Editor| (text(e).lines().nth(lc(e).0).unwrap().to_string(), lc(e).1);
    assert_eq!(at(&e), ("x 1:1: foo".to_string(), 3));
    arrive(&mut e, &[("b.rs", "foo b"), ("m/c.txt", "foo mc")], 40, false);
    assert_eq!(at(&e), ("x 1:1: foo".to_string(), 3));
    let marked = list.replace("  1:1: foo\n", "x 1:1: foo\n");
    // 終わると、題から途中の印が消える。残りも足される
    arrive(&mut e, &[("zz.txt", "foo zz")], 50, true);
    let want = marked
        .replace("m/a.txt\n", "b.rs\n  1:1: foo b\nm/a.txt\n")
        .replace("z.txt\n", "m/c.txt\n  1:1: foo mc\nz.txt\n");
    assert_eq!(text(&e), format!("検索: foo（8 件、7 ファイル）\n{want}zz.txt\n  1:1: foo zz\n"));
    assert_eq!(at(&e), ("x 1:1: foo".to_string(), 3));
    assert_eq!(echo(&e), "foo が 8 件見つかった");
    assert!(e.search_run.is_none());
    // 項目の番号は届いた順でも、n と RET は見えている順
    std::fs::write(t.path("b.rs"), "foo b\n").unwrap();
    keys(&mut e, "M-< C-n C-n n");
    assert_eq!(at(&e).0, "  1:1: foo b");
    keys(&mut e, "RET");
    assert_eq!(e.cur(1).name, "b.rs");
}

#[test]
fn 一覧に足しても_見えている所を保つ() {
    let t = Tmp::new("search-stream-top");
    let mut e = search_project(&t);
    search_by_hand(&mut e, "foo");
    arrive(&mut e, &[("m.txt", &"foo\n".repeat(60))], 1, false);
    keys(&mut e, "M->");
    e.frame(1);
    keys(&mut e, "C-p C-p");
    let seen = |e: &Editor| {
        let top = e.views[&1].top.line;
        (text(e).lines().nth(top).unwrap().to_string(), lc(e).0 - top)
    };
    let before = seen(&e);
    assert!(e.views[&1].top.line > 10, "{before:?}");
    arrive(&mut e, &[("a.txt", "foo\nfoo"), ("z.txt", "foo")], 2, false);
    e.frame(1);
    assert_eq!(seen(&e), before);
}

#[test]
fn 途中でやめても_そこまでの一覧を残す() {
    let t = Tmp::new("search-stream-quit");
    let mut e = search_project(&t);
    // C-g
    search_by_hand(&mut e, "foo");
    arrive(&mut e, &[("a.rs", "foo a")], 7, false);
    keys(&mut e, "C-g");
    e.poll_search();
    assert_eq!(text(&e), "検索: foo（1 件、1 ファイル）  途中でやめた（7 ファイルまで）\na.rs\n  1:1: foo a\n");
    assert_eq!(echo(&e), "検索をやめた（ここまでに 1 件）");
    // 続きが届いても、足さない
    arrive(&mut e, &[("b.rs", "foo")], 8, true);
    assert!(!text(&e).contains("b.rs"));
    // ほかの検索を始めた。前の一覧は、次の一致が見つかるまで残る
    keys(&mut e, "C-x 1");
    search_by_hand(&mut e, "foo");
    arrive(&mut e, &[("a.rs", "foo a")], 7, false);
    search_by_hand(&mut e, "bar");
    e.poll_search();
    assert!(text(&e).contains("途中でやめた") && echo(&e).contains("bar を探している"), "{} / {}", text(&e), echo(&e));
    arrive(&mut e, &[], 9, true);
    assert!(text(&e).starts_with("検索: foo（1 件") && echo(&e).contains("bar は見つからない"), "{}", echo(&e));
    // 一覧のバッファを閉じたら、やめる
    search_by_hand(&mut e, "foo");
    arrive(&mut e, &[("a.rs", "foo a")], 7, false);
    keys(&mut e, "C-x k RET");
    assert!(e.buffer_by_name("*search*").is_none());
    arrive(&mut e, &[("b.rs", "foo")], 8, false);
    assert!(e.search_run.is_none());
    e.poll_search();
    assert!(e.buffer_by_name("*search*").is_none());
}

#[test]
fn 途中の結果が届いたとき_ほかのことをしていれば_画面を変えない() {
    let t = Tmp::new("search-stream-busy");
    let mut e = search_project(&t);
    search_by_hand(&mut e, "foo");
    keys(&mut e, "C-n");
    arrive(&mut e, &[("a.rs", "foo a")], 7, false);
    arrive(&mut e, &[("b.rs", "foo b")], 8, false);
    assert_eq!(e.cur(1).name, "a.rs");
    assert!(buf_text(&e, "*search*").contains("検索中… 8 ファイル"));
    arrive(&mut e, &[], 9, true);
    assert_eq!(e.cur(1).name, "a.rs");
    assert_eq!(echo(&e), "foo が 2 件見つかった（*search* に出した）");
    // 置き換えは、そろってから出す
    keys(&mut e, "C-x p r");
    typing(&mut e, 1, "foo\nbar\n");
    e.grep.cancel();
    arrive(&mut e, &[("a.rs", "foo a")], 7, false);
    assert!(buf_text(&e, "*search*").starts_with("検索: foo（2 件"));
    assert!(e.search_run.is_some());
}

#[test]
fn 少しずつ足した一覧は_一度に作った一覧と同じになる() {
    let t = Tmp::new("search-stream-same");
    let mut e = search_project(&t);
    for i in 0..200 {
        std::fs::create_dir_all(t.path(&format!("d-{}", i % 9))).unwrap();
        std::fs::create_dir_all(t.path(&format!("d/{}", i % 5))).unwrap();
        std::fs::write(t.path(&format!("d-{}/{i}.txt", i % 9)), "foo\nbar foo\n").unwrap();
        std::fs::write(t.path(&format!("d/{}/{i}.txt", i % 5)), "foo\n").unwrap();
    }
    e.grep.set_tick(std::time::Duration::ZERO);
    keys(&mut e, "C-x p g");
    typing(&mut e, 1, "foo\n");
    search_wait(&mut e);
    let streamed = text(&e);
    assert!(streamed.starts_with("検索: foo（605 件、402 ファイル）\n"), "{}", &streamed[..80]);
    // g は、そろってから一度に作る
    keys(&mut e, "g");
    search_wait(&mut e);
    assert!(text(&e) == streamed);
}

#[test]
fn フォルダを選んで検索する() {
    let t = Tmp::new("search-rgrep");
    let mut e = search_project(&t);
    let out = Tmp::new("search-rgrep-out");
    std::fs::create_dir_all(out.path("notes/deep")).unwrap();
    std::fs::write(out.path("notes/x.md"), "foo one\n").unwrap();
    std::fs::write(out.path("notes/deep/y.txt"), "foo two\n").unwrap();
    std::fs::write(out.path("top.txt"), "foo\n").unwrap();
    let shown = |e: &Editor| -> Vec<String> {
        let c = e.views[&1].mini.as_ref().unwrap().comp.as_ref().unwrap();
        (0..c.shown.len()).map(|i| c.cand(i).text.clone()).collect()
    };
    keys(&mut e, "M-x");
    typing(&mut e, 1, "rgrep\n");
    assert!(echo_line(&mut e).contains("フォルダから検索"), "{}", echo_line(&mut e));
    typing(&mut e, 1, "foo\n");
    // いまのフォルダから。候補はフォルダだけ
    assert!(echo_line(&mut e).contains("探すフォルダ: "), "{}", echo_line(&mut e));
    assert_eq!(shown(&e), ["sub", ".git"]);
    keys(&mut e, "C-a C-k");
    typing(&mut e, 1, &format!("{}/no", out.path("").display().to_string().trim_end_matches(['/', '\\'])));
    assert_eq!(shown(&e), ["notes"]);
    // RET で中へ進み、もう一度 RET で決める
    keys(&mut e, "RET RET");
    search_wait(&mut e);
    assert_eq!(e.cur(1).name, "*search*");
    let s = text(&e);
    assert!(
        s.starts_with("検索: foo（2 件、2 ファイル） 範囲: ")
            && s.lines().next().unwrap().trim_end_matches(['/', '\\']).ends_with("notes"),
        "{s}"
    );
    assert!(s.contains("x.md\n  1:1: foo one\n") && !s.contains("top.txt"), "{s}");
    // 無いフォルダは、探さずに知らせる
    keys(&mut e, "M-x");
    typing(&mut e, 1, "rgrep\nfoo\n");
    typing(&mut e, 1, "nowhere\n");
    assert!(echo(&e).contains("フォルダではない"), "{}", echo(&e));
    assert!(e.search_run.is_none());
    // 尋ねない形。範囲も選べる
    let _ = eval(&mut e, r#"(require "syake/project-search")"#);
    let _ = eval(&mut e, &format!("(directory-search \"foo\" {:?} #f \"*.md\")", out.path("").display().to_string()));
    search_wait(&mut e);
    assert!(text(&e).starts_with("検索: foo（1 件、1 ファイル）"), "{}", text(&e));
}

#[test]
fn 拡張からプロジェクトを検索する() {
    let t = Tmp::new("search-ext");
    let mut e = search_project(&t);
    let _ = eval(&mut e, r#"(require "syake/project-search")"#);
    let _ = eval(&mut e, r#"(project-search "fo+\\." #t "*.txt")"#);
    search_wait(&mut e);
    assert!(text(&e).starts_with("正規表現の検索: fo+\\.（1 件、1 ファイル） 範囲: *.txt\n"), "{}", text(&e));
    let _ = eval(&mut e, r#"(project-search "foo")"#);
    search_wait(&mut e);
    assert!(text(&e).starts_with("検索: foo（5 件"), "{}", text(&e));
}

/// foo を bar に置き換える一覧を出した状態
fn replace_list(t: &Tmp) -> Editor {
    let mut e = search_project(t);
    keys(&mut e, "C-x p r");
    assert!(echo_line(&mut e).contains("プロジェクトで置き換え（既定は fn）: "), "{}", echo_line(&mut e));
    typing(&mut e, 1, "foo\n");
    assert!(echo_line(&mut e).contains("foo を何に置き換える: "), "{}", echo_line(&mut e));
    typing(&mut e, 1, "bar\n");
    search_wait(&mut e);
    e
}

fn buf_text(e: &Editor, name: &str) -> String {
    e.bufs[&e.buffer_by_name(name).unwrap()].buf.text()
}

#[test]
fn プロジェクトの一致をまとめて置き換える() {
    let t = Tmp::new("replace-project");
    let mut e = replace_list(&t);
    assert!(text(&e).starts_with("置き換え: foo → bar（5 か所、2 ファイル）\nSPC: "), "{}", text(&e));
    let want = [
        "a.rs",
        "  1:4: fn foo() {}",
        "    => fn bar() {}",
        "  2:9: let x = Foo + foo;",
        "    => let x = Bar + bar;",
        "sub/b.txt",
        "  1:3: foo.bar",
        "    => bar.bar",
        "  2:3: foo_bar",
        "    => bar_bar",
    ];
    assert_eq!(text(&e).lines().skip(3).collect::<Vec<_>>(), want);
    // 変更前と変更後に色が付く
    assert_eq!(
        styles(&e, 4..6),
        [("foo".to_string(), face::DIFF_REMOVED, 0), ("bar".to_string(), face::DIFF_ADDED, 0)]
    );
    // n は次の項目へ（変更後の行には止まらない）。d で外して次へ移る
    assert_eq!(lc(&e).0, 4);
    keys(&mut e, "n");
    assert_eq!(lc(&e).0, 6);
    keys(&mut e, "p d");
    assert_eq!((lc(&e).0, echo(&e).as_str()), (6, "5 か所のうち 4 か所を置き換える"));
    assert!(text(&e).contains("\nx 1:4: fn foo() {}\nx   => fn bar() {}\n"), "{}", text(&e));
    // 外したものは 2 行とも薄く、ほかの行の色はそのまま
    assert_eq!(styles(&e, 4..6).iter().map(|s| s.2).collect::<Vec<_>>(), [style::DIM; 2]);
    assert_eq!(styles(&e, 6..8).len(), 4);
    // 打ち直しても、外したものは保つ
    keys(&mut e, "r C-a C-k");
    typing(&mut e, 1, "baz\n");
    search_wait(&mut e);
    assert!(text(&e).contains("\nx 1:4: fn foo() {}\nx   => fn baz() {}\n"), "{}", text(&e));
    assert_eq!(lc(&e).0, 6, "同じ項目に留まる");
    // ファイルの見出しの d で、そのファイルのすべてを外す / 戻す
    keys(&mut e, "M-> C-p C-p C-p C-p C-p d");
    assert_eq!(echo(&e), "5 か所のうち 2 か所を置き換える");
    keys(&mut e, "d");
    assert_eq!(echo(&e), "5 か所のうち 4 か所を置き換える");
    // 当てる: 保存しない。ポイントがどこにあっても、外していないものすべて
    keys(&mut e, "C-c C-c");
    assert!(echo(&e).starts_with("2 ファイルの 4 か所を置き換えた"), "{}", echo(&e));
    assert_eq!(buf_text(&e, "a.rs"), "fn foo() {}\nlet x = Baz + baz;\n");
    assert_eq!(buf_text(&e, "b.txt"), "  baz.bar\n  baz_bar\n");
    assert_eq!(std::fs::read_to_string(t.path("sub/b.txt")).unwrap(), "  foo.bar\n  foo_bar\n");
    assert!(text(&e).contains("\nx 1:4: fn foo() {}\n") && text(&e).contains("\n+ 2:9: let x = Foo + foo;\n+   => "));
    // もう当てない。置き換えたものは外せない
    keys(&mut e, "C-c C-c");
    assert_eq!(echo(&e), "置き換えるものが無い");
    keys(&mut e, "d");
    assert!(echo(&e).contains("もう置き換えた"), "{}", echo(&e));
    // すべて済んだ後の g は、残っている一致を見せる
    keys(&mut e, "g");
    search_wait(&mut e);
    assert!(text(&e).starts_with("検索: foo（1 件、1 ファイル）\na.rs\nx 1:4: "), "{}", text(&e));
    // 移って、1 回の undo でファイルごとに戻る
    keys(&mut e, "M-< C-n C-n RET");
    assert_eq!((e.cur(1).name.as_str(), lc(&e)), ("a.rs", (0, 3)));
    keys(&mut e, "C-/");
    assert_eq!(text(&e), "fn foo() {}\nlet x = Foo + foo;\n");
}

#[test]
fn 一覧から_1_つずつ置き換える() {
    let t = Tmp::new("replace-step");
    let mut e = replace_list(&t);
    // SPC で置き換えて次へ移り、その場所をほかのウィンドウに見せる
    keys(&mut e, "SPC");
    assert_eq!(echo(&e), "1 か所を置き換えた。残り 4 か所（未保存）");
    assert_eq!((lc(&e).0, e.cur(1).name.as_str()), (6, "*search*"));
    assert_eq!(buf_text(&e, "a.rs"), "fn bar() {}\nlet x = Foo + foo;\n");
    let shown = |e: &Editor| {
        let o = e.views[&1].wins.others.values().next().unwrap();
        e.bufs[&o.buf_id()].name.clone()
    };
    // n で飛ばす。y は SPC と同じ
    keys(&mut e, "n");
    assert_eq!((lc(&e).0, shown(&e).as_str()), (9, "b.txt"));
    keys(&mut e, "y");
    assert_eq!(buf_text(&e, "b.txt"), "  bar.bar\n  foo_bar\n");
    // ! は、ここから後ろだけ（飛ばしたものは残す）
    keys(&mut e, "!");
    assert_eq!(echo(&e), "1 ファイルの 1 か所を置き換えた（未保存。C-x s で保存）");
    assert_eq!(buf_text(&e, "b.txt"), "  bar.bar\n  bar_bar\n");
    assert_eq!(buf_text(&e, "a.rs"), "fn bar() {}\nlet x = Foo + foo;\n");
    keys(&mut e, "SPC");
    assert!(echo(&e).contains("この行の後ろに、置き換えるものは無い"), "{}", echo(&e));
    // 戻って SPC。1 つずつ undo で戻せる
    keys(&mut e, "p p SPC");
    assert_eq!(echo(&e), "1 か所を置き換えた。残り 0 か所（未保存）".replace("1 か所を", "2 か所を"));
    let a = e.buffer_by_name("a.rs").unwrap();
    e.bufs.get_mut(&a).unwrap().buf.undo();
    assert_eq!(buf_text(&e, "a.rs"), "fn bar() {}\nlet x = Foo + foo;\n");
    // 改行を入れると、後ろの項目の行がずれる
    let t = Tmp::new("replace-step-nl");
    let mut e = replace_list(&t);
    e.kill_ring.push("X\nY".into());
    keys(&mut e, "r C-a C-k C-y RET");
    search_wait(&mut e);
    keys(&mut e, "SPC SPC");
    assert_eq!(buf_text(&e, "a.rs"), "fn X\nY() {}\nlet x = X\nY + X\nY;\n");
}

#[test]
fn 検索の文字列を打つ途中で正規表現に切り替えても_カーソルは動かない() {
    let t = Tmp::new("search-toggle");
    let mut e = search_project(&t);
    keys(&mut e, "C-x p g");
    typing(&mut e, 1, "fo(o");
    keys(&mut e, "C-b C-b M-r M-r DEL");
    typing(&mut e, 1, "u");
    let m = e.views[&1].mini.as_ref().unwrap();
    assert_eq!((m.text.as_str(), m.cursor), ("fu(o", 2));
    assert!(echo_line(&mut e).contains("プロジェクトから検索（既定は fn）: "), "{}", echo_line(&mut e));
    // 断りには、拡張のファイルの場所を付けない
    keys(&mut e, "M-r RET");
    assert!(echo(&e).starts_with("正規表現の誤り: "), "{}", echo(&e));
}

#[test]
fn 拡張を読み直した後の一覧は_探し直すように知らせる() {
    let t = Tmp::new("search-reload");
    let mut e = replace_list(&t);
    std::fs::write(t.path("init.scm"), "; 変えた\n").unwrap();
    ext_wait(&mut e);
    keys(&mut e, "C-x p g");
    keys(&mut e, "C-g");
    keys(&mut e, "C-c C-c");
    assert!(echo(&e).contains("この一覧はもう使えない"), "{}", echo(&e));
    assert_eq!(buf_text(&e, "a.rs"), "fn foo() {}\nlet x = Foo + foo;\n");
}

#[test]
fn 拡張から探して_選んだ所だけを置き換える() {
    let t = Tmp::new("grep-api");
    let mut e = search_project(&t);
    // M-: の式は 1 行で打つ
    let ev = |e: &mut Editor, s: &str| eval(e, &s.split('\n').map(str::trim).collect::<Vec<_>>().join(" "));
    let src = r#"(begin
      (define got #f)
      (project-grep "foo" (lambda (r) (set! got r)) '(to . "bar") '(files . "a.rs")))"#;
    let _ = ev(&mut e, src);
    search_wait(&mut e);
    let info = r#"(let ([m (cadr (hash-ref got 'matches))])
      (list (hash-ref got 'count) (hash-ref got 'files) (hash-ref got 'limit) (hash-ref got 'state) (grep-match? m)
            (grep-match-label m) (grep-match-line m) (grep-match-column m) (grep-match-count m)
            (grep-match-text m 'added) (grep-match-replacement m #f)))"#;
    assert_eq!(
        ev(&mut e, info),
        r#"(3 1 #false idle #true "a.rs" 2 9 2 ("let x = " ("Foo" added) " + " ("foo" added) ";") ("let x = Bar + bar;"))"#
    );
    // 同じものを 2 度渡しても、1 度しか置き換えない
    let twice = r#"(let ([r (grep-replace! (list (cadr (hash-ref got 'matches)) (cadr (hash-ref got 'matches))))])
      (list (hash-ref r 'done) (hash-ref r 'count) (hash-ref r 'files) (hash-ref r 'skipped)))"#;
    assert_eq!(ev(&mut e, twice), "((#true #false) 2 1 2)");
    assert_eq!(buf_text(&e, "a.rs"), "fn foo() {}\nlet x = Bar + bar;\n");
    // 置き換えた後の文字列が無ければ、置き換えない
    let _ = eval(&mut e, r#"(project-grep "foo" (lambda (r) (set! got r)))"#);
    search_wait(&mut e);
    assert!(eval(&mut e, "(grep-replace! (hash-ref got 'matches))").contains("置き換えた後の文字列が無い"));
}

#[test]
fn 色の付いた文字をまとめて入れ_一部の色を外す() {
    let (mut e, _t) = ext_ed("", "");
    let _ = eval(&mut e, r#"(insert-styled! (list "あ" (list "bc" 'bold) "\n" (list "de" 'dim)))"#);
    assert_eq!(text(&e), "あbc\nde");
    assert_eq!(styles(&e, 0..1), [("bc".to_string(), face::STRONG, 0)]);
    let _ = eval(&mut e, "(remove-faces! 0 5)");
    let left = e.cur(1).ext_faces.as_ref().unwrap().visible(&e.cur(1).buf, 0..8);
    assert_eq!(left.iter().map(|f| (f.0.start, f.0.end)).collect::<Vec<_>>(), [(6, 8)]);
    assert!(eval(&mut e, "(insert-styled! (list 1))").contains("insert-styled!"));
}

#[test]
fn 検索の一覧で外してから置き換える() {
    let t = Tmp::new("search-exclude");
    let mut e = search_project(&t);
    keys(&mut e, "C-x p g");
    typing(&mut e, 1, "foo\n");
    search_wait(&mut e);
    keys(&mut e, "d");
    assert_eq!(echo(&e), "5 か所のうち 4 か所を置き換える（r で始める）");
    assert!(text(&e).contains("\nx 1:4: fn foo() {}\n  2:9: "), "{}", text(&e));
    keys(&mut e, "r");
    typing(&mut e, 1, "bar\n");
    search_wait(&mut e);
    keys(&mut e, "C-c C-c");
    assert_eq!(buf_text(&e, "a.rs"), "fn foo() {}\nlet x = Bar + bar;\n");
}

#[test]
fn 置き換えられない所は残して知らせる() {
    let t = Tmp::new("replace-skip");
    let mut e = search_project(&t);
    std::fs::write(t.path("c.txt"), "foo\n").unwrap();
    std::fs::write(t.path("d.txt"), b"foo \x80\xff\xfe\x81\n").unwrap();
    e.find_file(1, &t.path("sub/b.txt"), false);
    e.bufs.get_mut(&e.views[&1].buf.clone()).unwrap().read_only = true;
    e.find_file(1, &t.path("a.rs"), false);
    // 正規表現。\1 と改行も使える
    keys(&mut e, "C-u C-x p r M-r");
    typing(&mut e, 1, "(f)oo\n");
    typing(&mut e, 1, "a.rs *.txt\n");
    typing(&mut e, 1, "\\1<\\&>");
    e.kill_ring.push("\n".into());
    keys(&mut e, "C-y RET");
    search_wait(&mut e);
    assert!(text(&e).contains("=> let x = F<Foo>↵ + f<foo>↵;"), "{}", text(&e));
    // 検索した後に a.rs の 1 行目を変える
    let a = e.buffer_by_name("a.rs").unwrap();
    e.bufs.get_mut(&a).unwrap().buf.edit(0..2, "FN");
    keys(&mut e, "C-c C-c");
    assert_eq!(e.bufs[&a].buf.text(), "FN foo() {}\nlet x = F<Foo>\n + f<foo>\n;\n");
    let c = e.buffer_by_name("c.txt").unwrap();
    assert_eq!(e.bufs[&c].buf.text(), "f<foo>\n\n");
    let b = e.buffer_by_name("b.txt").unwrap();
    assert_eq!(e.bufs[&b].buf.text(), "  foo.bar\n  foo_bar\n", "読み取り専用");
    assert!(echo(&e).contains("a.rs が、検索した後に変わった"), "{}", echo(&e));
    // 置き換えなかったものは、印の無いまま残る。打ち直せる
    assert!(text(&e).contains("\n  1:3: foo.bar\n") && text(&e).contains("\n+ 1:1: foo\n"), "{}", text(&e));
    keys(&mut e, "r C-a C-k");
    typing(&mut e, 1, "x\n");
    search_wait(&mut e);
    assert!(text(&e).starts_with("置き換え: "), "{}", text(&e));
    // C-c C-k でやめる
    keys(&mut e, "C-c C-k");
    search_wait(&mut e);
    assert!(text(&e).starts_with("正規表現の検索: "), "{}", text(&e));
}

#[test]
fn 自動保存の残っているファイルは置き換えない() {
    let t = Tmp::new("replace-autosave");
    let mut e = search_project(&t);
    std::fs::create_dir_all(t.path("as")).unwrap();
    let saver = crate::autosave::AutoSave::sync(t.path("as"));
    saver.write(&t.path("sub/b.txt"), None, Buffer::from_text("大事な変更\n").snapshot());
    e.autosave = Some(saver);
    let _ = eval(&mut e, r#"(require "syake/project-search")"#);
    let _ = eval(&mut e, r#"(project-replace "foo" "bar" #f "*.txt")"#);
    search_wait(&mut e);
    keys(&mut e, "C-c C-c");
    assert!(echo(&e).contains("自動保存が残っている"), "{}", echo(&e));
    assert!(e.buffer_by_name("b.txt").is_none());
    assert_eq!(e.autosave.as_ref().unwrap().read(&t.path("sub/b.txt")).unwrap().text, "大事な変更\n");
    assert!(text(&e).starts_with("置き換え: "), "一覧は残す");
}

#[test]
fn 残りをすべて保存する() {
    let t = Tmp::new("save-rest");
    let mut e = ed("");
    for n in ["a", "b", "c", "d"] {
        std::fs::write(t.path(n), "x\n").unwrap();
        e.find_file(1, &t.path(n), false);
        typing(&mut e, 1, n);
    }
    // c は外部でも変わっている
    std::fs::write(t.path("c"), "other\n").unwrap();
    keys(&mut e, "C-x s n !");
    assert!(e.views[&1].mini.is_none());
    assert_eq!(echo(&e), "2 個のファイルを保存した  保存していない: c（それぞれ C-x C-s で）");
    let disk = |n: &str| std::fs::read_to_string(t.path(n)).unwrap();
    assert_eq!([disk("a"), disk("b"), disk("c"), disk("d")], ["x\n", "bx\n", "other\n", "dx\n"]);
}
