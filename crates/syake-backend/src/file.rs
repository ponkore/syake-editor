//! ファイルの読み書き（docs/concept-r4.md §5-14、§5-13）。
//!
//! - 開く: 文字コードを判定する（BOM → editorconfig の `charset` → 中身から推測）。改行コード
//!   （LF / CRLF。混ざっていれば多い方）、BOM の有無、末尾の改行の有無を覚えて、保存のときに元に戻す
//! - 保存: 同じフォルダの一時ファイルに書いて置き換える。置き換えでは元のファイルの属性を再現できない場合
//!   （ハードリンク、他人のファイル）や、置き換えに失敗した場合は、その場で書き換える
//! - 文字コードに変換できない文字があれば、保存しない（勝手に `?` などに置き換えない）

use std::fs;
use std::hash::Hasher;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use syake_i18n::tr;

use encoding_rs::Encoding;

/// これより大きいファイルは、開く前に確かめる（【案】。emacs の large-file-warning-threshold は 10 MB）
pub const LARGE_FILE: u64 = 64 * 1024 * 1024;

/// バイナリファイルの判定で見る先頭のバイト数
pub const SNIFF: usize = 8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// encoding_rs の文字コード（Shift_JIS、EUC-JP、ISO-2022-JP、windows-1252 など）
    Other(&'static Encoding),
}

impl Charset {
    pub fn name(&self) -> &'static str {
        match self {
            Charset::Utf8 => "UTF-8",
            Charset::Utf16Le => "UTF-16LE",
            Charset::Utf16Be => "UTF-16BE",
            Charset::Other(e) => e.name(),
        }
    }

    fn is_utf16(&self) -> bool {
        matches!(self, Charset::Utf16Le | Charset::Utf16Be)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
}

/// ファイルの形式。保存のときに元に戻すもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub charset: Charset,
    pub bom: bool,
    pub eol: Eol,
    /// 保存のとき、末尾に改行が無ければ加える
    pub final_newline: bool,
}

impl Default for Format {
    fn default() -> Self {
        Self { charset: Charset::Utf8, bom: false, eol: Eol::Lf, final_newline: true }
    }
}

impl Format {
    /// モードラインに出す短い表記
    pub fn label(&self) -> String {
        let bom = if self.bom && !self.charset.is_utf16() { "-BOM" } else { "" };
        let eol = match self.eol {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
        };
        format!("{}{bom} {eol}", self.charset.name())
    }
}

/// editorconfig の指定（`.editorconfig` が無ければ、すべて None）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditorConfig {
    /// (文字コード, BOM を付けるか)
    pub charset: Option<(Charset, bool)>,
    pub eol: Option<Eol>,
    pub final_newline: Option<bool>,
    /// 字下げにタブを使うか（indent_style）
    pub indent_tabs: Option<bool>,
    /// 字下げの幅（indent_size。tab なら tab_width）
    pub indent_size: Option<usize>,
    /// タブの幅（tab_width。無ければ indent_size と同じ）
    pub tab_width: Option<usize>,
    pub trim_trailing: Option<bool>,
}

impl EditorConfig {
    pub fn for_path(path: &Path) -> Self {
        use ec4rs::property::{
            Charset as C, EndOfLine, FinalNewline, IndentSize, IndentStyle, TabWidth, TrimTrailingWs,
        };
        let Ok(mut props) = ec4rs::properties_of(path) else { return Self::default() };
        // tab_width と indent_size の片方だけなら、もう片方を仕様のとおりに補う
        props.use_fallbacks();
        Self {
            charset: props.get::<C>().ok().map(|c| match c {
                C::Utf8 => (Charset::Utf8, false),
                C::Utf8Bom => (Charset::Utf8, true),
                C::Utf16Le => (Charset::Utf16Le, true),
                C::Utf16Be => (Charset::Utf16Be, true),
                C::Latin1 => (Charset::Other(encoding_rs::WINDOWS_1252), false),
            }),
            // CR だけの改行は扱わない（Phase 1 では LF にする）
            eol: props.get::<EndOfLine>().ok().map(|e| if e == EndOfLine::CrLf { Eol::Crlf } else { Eol::Lf }),
            final_newline: props.get::<FinalNewline>().ok().map(|FinalNewline::Value(b)| b),
            indent_tabs: props.get::<IndentStyle>().ok().map(|s| s == IndentStyle::Tabs),
            indent_size: match props.get::<IndentSize>().ok() {
                Some(IndentSize::Value(n)) => Some(n),
                Some(IndentSize::UseTabWidth) => props.get::<TabWidth>().ok().map(|TabWidth::Value(n)| n),
                None => None,
            },
            tab_width: props.get::<TabWidth>().ok().map(|TabWidth::Value(n)| n),
            trim_trailing: props.get::<TrimTrailingWs>().ok().map(|TrimTrailingWs::Value(b)| b),
        }
    }

    /// 新しいファイルの形式（指定が無ければ UTF-8、LF）
    #[cfg(test)]
    pub fn new_file_format(&self) -> Format {
        self.new_file_format_or(Coding { charset: Charset::Utf8, bom: false, eol: None })
    }

    /// 新しいファイルの形式。editorconfig に指定が無ければ `d`（設定の files.new_file_coding）に従う
    pub fn new_file_format_or(&self, d: Coding) -> Format {
        let (charset, bom) = self.charset.unwrap_or((d.charset, d.bom));
        let eol = self.eol.or(d.eol).unwrap_or(Eol::Lf);
        Format { charset, bom, eol, final_newline: self.final_newline.unwrap_or(true) }
    }
}

/// 読み込んだ結果
#[derive(Debug)]
pub struct Decoded {
    /// 改行は `\n` にそろえたもの（LF と CRLF が混ざっていて LF が多ければ、`\r` は残る）
    pub text: String,
    pub format: Format,
    /// 文字コードとして読めないバイトがあり、置き換え文字にした（保存すると壊れるので、保存しない）
    pub lossy: bool,
}

/// バイナリファイルらしいか（先頭に NUL がある。UTF-16 は除く）
pub fn looks_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(SNIFF)];
    let utf16_bom = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    !utf16_bom && head.contains(&0)
}

pub fn decode(bytes: &[u8], ec: &EditorConfig) -> Decoded {
    let (charset, bom, body) = detect(bytes, ec);
    finish(charset, bom, body, None, ec)
}

/// 文字コードを指定して読む（revert-buffer-with-coding-system）。その文字コードの BOM があれば取り除く
pub fn decode_as(bytes: &[u8], c: Coding, ec: &EditorConfig) -> Decoded {
    let (bom, body) = match Encoding::for_bom(bytes) {
        Some((e, n)) if charset_of_encoding(e) == c.charset => (true, &bytes[n..]),
        _ => (c.bom, bytes),
    };
    finish(c.charset, bom, body, c.eol, ec)
}

fn charset_of_encoding(e: &'static Encoding) -> Charset {
    if e == encoding_rs::UTF_8 {
        Charset::Utf8
    } else if e == encoding_rs::UTF_16LE {
        Charset::Utf16Le
    } else if e == encoding_rs::UTF_16BE {
        Charset::Utf16Be
    } else {
        Charset::Other(e)
    }
}

/// 文字コードで読み、改行をそろえる（`eol` が None なら多い方にする）
fn finish(charset: Charset, bom: bool, body: &[u8], eol: Option<Eol>, ec: &EditorConfig) -> Decoded {
    let (text, lossy) = match charset {
        Charset::Utf8 => match std::str::from_utf8(body) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (String::from_utf8_lossy(body).into_owned(), true),
        },
        Charset::Utf16Le => decode_with(encoding_rs::UTF_16LE, body),
        Charset::Utf16Be => decode_with(encoding_rs::UTF_16BE, body),
        Charset::Other(e) => decode_with(e, body),
    };
    let (text, eol) = match eol {
        None => normalize_eol(text),
        Some(Eol::Crlf) => (text.replace("\r\n", "\n"), Eol::Crlf),
        Some(Eol::Lf) => (text, Eol::Lf),
    };
    let final_newline = ec.final_newline.unwrap_or(text.is_empty() || text.ends_with('\n'));
    Decoded { text, format: Format { charset, bom, eol, final_newline }, lossy }
}

/// 指定した文字コード（revert-buffer-with-coding-system）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coding {
    pub charset: Charset,
    pub bom: bool,
    /// None なら中身から決める
    pub eol: Option<Eol>,
}

/// 指定できる文字コード（名前は emacs に合わせる）と説明。`-unix`（LF）と `-dos`（CRLF）を付けると改行コードも決める
pub(crate) const CODINGS: &[(&str, &str)] = &[
    ("utf-8", "UTF-8 (without BOM)"),
    ("utf-8-with-signature", "UTF-8 (with BOM)"),
    ("utf-16le", "UTF-16LE (without BOM)"),
    ("utf-16le-with-signature", "UTF-16LE (with BOM)"),
    ("utf-16be", "UTF-16BE (without BOM)"),
    ("utf-16be-with-signature", "UTF-16BE (with BOM)"),
    ("shift_jis", "Shift_JIS (including the characters of Windows CP932)"),
    ("cp932", "same as shift_jis"),
    ("euc-jp", "EUC-JP"),
    ("iso-2022-jp", "ISO-2022-JP (JIS)"),
    ("windows-1252", "Western European (including Latin-1)"),
    ("gb18030", "Chinese (simplified, including GBK)"),
    ("big5", "Chinese (traditional)"),
    ("euc-kr", "Korean"),
];

/// 名前の別名（emacs の名前など）
fn coding_alias(name: &str) -> &str {
    match name {
        "sjis" | "shift-jis" | "japanese-shift-jis" | "japanese-cp932" | "windows-31j" => "shift_jis",
        "japanese-iso-8bit" | "eucjp" => "euc-jp",
        "junet" | "jis" => "iso-2022-jp",
        "latin-1" | "iso-latin-1" | "iso-8859-1" | "cp1252" => "windows-1252",
        "gbk" | "chinese-gbk" => "gb18030",
        "utf-8-bom" | "utf-8-sig" => "utf-8-with-signature",
        "utf8" => "utf-8",
        n => n,
    }
}

/// 候補に出す名前と説明（改行コードを付けたものも含む）
pub fn coding_names() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, desc) in CODINGS {
        let desc = syake_i18n::text(desc);
        out.push((name.to_string(), desc.to_string()));
        out.push((format!("{name}-unix"), tr!("{coding}, LF line endings", coding = desc)));
        out.push((format!("{name}-dos"), tr!("{coding}, CRLF line endings", coding = desc)));
    }
    out
}

/// 文字コードの名前を読む（大文字と小文字は区別しない）
pub fn parse_coding(name: &str) -> Option<Coding> {
    let name = name.trim().to_ascii_lowercase();
    let (base, eol) = if let Some(b) = name.strip_suffix("-unix") {
        (b, Some(Eol::Lf))
    } else if let Some(b) = name.strip_suffix("-dos") {
        (b, Some(Eol::Crlf))
    } else {
        (name.as_str(), None)
    };
    let (charset, bom) = match coding_alias(base) {
        "utf-8" => (Charset::Utf8, false),
        "utf-8-with-signature" => (Charset::Utf8, true),
        "utf-16le" => (Charset::Utf16Le, false),
        "utf-16le-with-signature" => (Charset::Utf16Le, true),
        "utf-16be" => (Charset::Utf16Be, false),
        "utf-16be-with-signature" => (Charset::Utf16Be, true),
        "shift_jis" | "cp932" => (Charset::Other(encoding_rs::SHIFT_JIS), false),
        "euc-jp" => (Charset::Other(encoding_rs::EUC_JP), false),
        "iso-2022-jp" => (Charset::Other(encoding_rs::ISO_2022_JP), false),
        "windows-1252" => (Charset::Other(encoding_rs::WINDOWS_1252), false),
        "gb18030" => (Charset::Other(encoding_rs::GB18030), false),
        "big5" => (Charset::Other(encoding_rs::BIG5), false),
        "euc-kr" => (Charset::Other(encoding_rs::EUC_KR), false),
        _ => return None,
    };
    Some(Coding { charset, bom, eol })
}

fn decode_with(e: &'static Encoding, body: &[u8]) -> (String, bool) {
    let (s, had_errors) = e.decode_without_bom_handling(body);
    (s.into_owned(), had_errors)
}

/// (文字コード, BOM があるか, BOM の後ろ)
fn detect<'a>(bytes: &'a [u8], ec: &EditorConfig) -> (Charset, bool, &'a [u8]) {
    // 1. BOM
    if let Some((e, n)) = Encoding::for_bom(bytes) {
        let c = if e == encoding_rs::UTF_8 {
            Charset::Utf8
        } else if e == encoding_rs::UTF_16LE {
            Charset::Utf16Le
        } else {
            Charset::Utf16Be
        };
        return (c, true, &bytes[n..]);
    }
    // 2. editorconfig。その文字コードとして読めなければ、中身から推測する
    if let Some((c, bom)) = ec.charset {
        let ok = match c {
            Charset::Utf8 => std::str::from_utf8(bytes).is_ok(),
            Charset::Utf16Le => {
                encoding_rs::UTF_16LE.decode_without_bom_handling_and_without_replacement(bytes).is_some()
            }
            Charset::Utf16Be => {
                encoding_rs::UTF_16BE.decode_without_bom_handling_and_without_replacement(bytes).is_some()
            }
            Charset::Other(e) => e.decode_without_bom_handling_and_without_replacement(bytes).is_some(),
        };
        if ok {
            return (c, bom, bytes);
        }
    }
    // 3. 中身から推測する。UTF-8 として正しければ UTF-8（ただし ESC があれば ISO-2022-JP かもしれない）
    let valid_utf8 = std::str::from_utf8(bytes).is_ok();
    if valid_utf8 && !bytes.contains(&0x1B) {
        return (Charset::Utf8, false, bytes);
    }
    let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    det.feed(bytes, true);
    let e = det.guess(None, chardetng::Utf8Detection::Allow);
    let c = if e == encoding_rs::UTF_8 || (valid_utf8 && e != encoding_rs::ISO_2022_JP) {
        Charset::Utf8
    } else {
        Charset::Other(e)
    };
    (c, false, bytes)
}

/// CRLF が LF より多ければ CRLF のファイルとして、`\r\n` を `\n` にする
fn normalize_eol(text: String) -> (String, Eol) {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf { (text.replace("\r\n", "\n"), Eol::Crlf) } else { (text, Eol::Lf) }
}

/// 文字コードに変換できない文字
#[derive(Debug, PartialEq, Eq)]
pub struct Unmappable {
    pub ch: char,
    /// 何行目か（1 から）
    pub line: usize,
}

impl std::fmt::Display for Unmappable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = format!("U+{:04X}", self.ch as u32);
        f.write_str(&tr!("'{char}' ({code}, line {line})", char = self.ch, code, line = self.line))
    }
}

/// 保存するバイト列を作る
pub fn encode(text: &str, f: &Format) -> Result<Vec<u8>, Unmappable> {
    let text: std::borrow::Cow<str> = match f.eol {
        Eol::Lf => text.into(),
        Eol::Crlf => text.replace('\n', "\r\n").into(),
    };
    let mut out = Vec::with_capacity(text.len() + 3);
    match f.charset {
        Charset::Utf8 => {
            if f.bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
        }
        // encoding_rs は UTF-16 に変換しない（Web の仕様に従うため）ので、自分で行う
        Charset::Utf16Le | Charset::Utf16Be => {
            let le = f.charset == Charset::Utf16Le;
            let unit = |u: u16| if le { u.to_le_bytes() } else { u.to_be_bytes() };
            if f.bom {
                out.extend_from_slice(&unit(0xFEFF));
            }
            for u in text.encode_utf16() {
                out.extend_from_slice(&unit(u));
            }
        }
        Charset::Other(e) => {
            let mut enc = e.new_encoder();
            let mut src: &str = &text;
            let mut buf = vec![0u8; 8192];
            loop {
                let (r, read, written) = enc.encode_from_utf8_without_replacement(src, &mut buf, true);
                out.extend_from_slice(&buf[..written]);
                src = &src[read..];
                match r {
                    encoding_rs::EncoderResult::InputEmpty => break,
                    encoding_rs::EncoderResult::OutputFull => {}
                    encoding_rs::EncoderResult::Unmappable(ch) => {
                        let at = text.len() - src.len() - ch.len_utf8();
                        let line = text[..at].matches('\n').count() + 1;
                        return Err(Unmappable { ch, line });
                    }
                }
            }
        }
    }
    Ok(out)
}

/// 中身のハッシュ（外部変更の検知に使う。§5-14）
pub fn hash(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

/// 保存の方式
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// 一時ファイルに書いて置き換えた
    Replace,
    /// その場で書き換えた
    InPlace,
}

/// シンボリックリンクをたどった先（リンク先に書くため）。リンク先が無くてもよい
pub fn resolve_links(path: &Path) -> io::Result<PathBuf> {
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let target = fs::read_link(&p)?;
                p = match p.parent() {
                    Some(dir) => dir.join(target),
                    None => target,
                };
            }
            _ => return Ok(p),
        }
    }
    Err(io::Error::other(tr!("Too many levels of symbolic links (a loop?)")))
}

/// `path` に `bytes` を書く
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<Method> {
    let path = resolve_links(path)?;
    let meta = match fs::metadata(&path) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(m) = &meta {
        if m.is_dir() {
            return Err(io::Error::other(tr!("Cannot write to a directory")));
        }
        if m.permissions().readonly() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, tr!("Writing is not permitted")));
        }
        if imp::must_write_in_place(&path, m)? {
            write_in_place(&path, bytes)?;
            return Ok(Method::InPlace);
        }
    }
    match write_replace(&path, bytes, meta.as_ref()) {
        Ok(()) => Ok(Method::Replace),
        // 置き換えに失敗したら（Windows で他のプロセスが開いている、フォルダに書けないなど）、その場で書き換える
        Err(e) if meta.is_some() => match write_in_place(&path, bytes) {
            Ok(()) => Ok(Method::InPlace),
            Err(e2) => Err(io::Error::new(
                e2.kind(),
                tr!("{error} (replacing the file also failed: {reason})", error = e2, reason = e),
            )),
        },
        Err(e) => Err(e),
    }
}

fn write_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).truncate(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn write_replace(path: &Path, bytes: &[u8], meta: Option<&fs::Metadata>) -> io::Result<()> {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().ok_or_else(|| io::Error::other(tr!("No file name")))?;
    let tmp = dir.join(format!(
        ".{}.syake-{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if let Some(m) = meta {
            imp::copy_owner_and_mode(&f, m)?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        imp::replace(&tmp, path, meta.is_some())?;
        imp::sync_dir(dir);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(unix)]
mod imp {
    use std::fs::{self, File};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    /// ハードリンクがある（置き換えるとリンクが切れる）、または他人のファイル（所有者を再現できない）
    pub fn must_write_in_place(_path: &Path, m: &fs::Metadata) -> io::Result<bool> {
        Ok(m.nlink() > 1 || m.uid() != unsafe { libc::geteuid() })
    }

    pub fn copy_owner_and_mode(f: &File, m: &fs::Metadata) -> io::Result<()> {
        // グループが違えば合わせる（自分が属するグループでなければ失敗し、その場で書き換える方式になる）
        if m.gid() != unsafe { libc::getegid() } && unsafe { libc::fchown(f.as_raw_fd(), u32::MAX, m.gid()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        f.set_permissions(m.permissions())
    }

    pub fn replace(tmp: &Path, path: &Path, _exists: bool) -> io::Result<()> {
        fs::rename(tmp, path)
    }

    /// rename をディスクに書き込む
    pub fn sync_dir(dir: &Path) {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::{self, File};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle, REPLACE_FILE_FLAGS, ReplaceFileW,
    };
    use windows::core::PCWSTR;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// ハードリンクがある（置き換えるとリンクが切れる）
    pub fn must_write_in_place(path: &Path, _m: &fs::Metadata) -> io::Result<bool> {
        let f = File::open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }?;
        Ok(info.nNumberOfLinks > 1)
    }

    /// 所有者、ACL、属性は ReplaceFileW が元のファイルから引き継ぐ
    pub fn copy_owner_and_mode(_f: &File, _m: &fs::Metadata) -> io::Result<()> {
        Ok(())
    }

    pub fn replace(tmp: &Path, path: &Path, exists: bool) -> io::Result<()> {
        if !exists {
            return fs::rename(tmp, path);
        }
        let (dst, src) = (wide(path), wide(tmp));
        unsafe {
            ReplaceFileW(PCWSTR(dst.as_ptr()), PCWSTR(src.as_ptr()), PCWSTR::null(), REPLACE_FILE_FLAGS(0), None, None)
        }?;
        Ok(())
    }

    pub fn sync_dir(_dir: &Path) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(bytes: &[u8]) -> Decoded {
        decode(bytes, &EditorConfig::default())
    }

    #[test]
    fn utf8_と_bom() {
        let d = dec("日本語\n".as_bytes());
        assert_eq!((d.text.as_str(), d.format.label(), d.lossy), ("日本語\n", "UTF-8 LF".into(), false));
        let d = dec(b"\xEF\xBB\xBFabc");
        assert_eq!((d.text.as_str(), d.format.label(), d.format.final_newline), ("abc", "UTF-8-BOM LF".into(), false));
        assert_eq!(encode(&d.text, &d.format).unwrap(), b"\xEF\xBB\xBFabc");
    }

    #[test]
    fn 日本語の文字コードを推測して元に戻す() {
        let text = "日本語のテキストです。\nカタカナとひらがな、漢字を含む。\n";
        for e in [encoding_rs::SHIFT_JIS, encoding_rs::EUC_JP, encoding_rs::ISO_2022_JP] {
            let (bytes, _, err) = e.encode(text);
            assert!(!err);
            let d = dec(&bytes);
            assert_eq!(d.format.charset, Charset::Other(e), "{}", e.name());
            assert_eq!(d.text, text);
            assert!(!d.lossy);
            assert_eq!(encode(&d.text, &d.format).unwrap(), bytes, "{} に戻す", e.name());
        }
    }

    #[test]
    fn utf16() {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend("a日\r\nb\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(!looks_binary(&bytes));
        let d = dec(&bytes);
        assert_eq!((d.text.as_str(), d.format.label()), ("a日\nb\n", "UTF-16LE CRLF".into()));
        assert_eq!(encode(&d.text, &d.format).unwrap(), bytes);
    }

    #[test]
    fn 改行コードは多い方() {
        let d = dec(b"a\r\nb\r\nc\n");
        assert_eq!((d.text.as_str(), d.format.eol), ("a\nb\nc\n", Eol::Crlf));
        assert_eq!(encode(&d.text, &d.format).unwrap(), b"a\r\nb\r\nc\r\n", "混ざっていたら多い方にそろえる");
        let d = dec(b"a\r\nb\nc\n");
        assert_eq!((d.text.as_str(), d.format.eol), ("a\r\nb\nc\n", Eol::Lf));
        assert_eq!(encode(&d.text, &d.format).unwrap(), b"a\r\nb\nc\n", "LF が多ければ CR は残してそのまま戻す");
    }

    #[test]
    fn 変換できない文字は保存しない() {
        crate::test_ja();
        let f = Format { charset: Charset::Other(encoding_rs::SHIFT_JIS), ..Format::default() };
        let e = encode("あい\nう😀え\n", &f).unwrap_err();
        assert_eq!(e, Unmappable { ch: '😀', line: 2 });
        assert_eq!(e.to_string(), "「😀」（U+1F600、2 行目）");
        // 長い文章でも、変換の途中で区切っても正しく変換する
        let long = "漢字".repeat(10000);
        assert_eq!(encode(&long, &f).unwrap(), encoding_rs::SHIFT_JIS.encode(&long).0.into_owned());
    }

    #[test]
    fn 読めないバイトと_バイナリ() {
        let ec = EditorConfig { charset: Some((Charset::Utf8, false)), ..Default::default() };
        // editorconfig で UTF-8 と指定されていても、UTF-8 として読めなければ推測する
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本語の文章です。");
        assert_eq!(decode(&sjis, &ec).format.charset, Charset::Other(encoding_rs::SHIFT_JIS));
        assert!(looks_binary(b"\x7fELF\x02\x01\x01\x00\x00"));
        assert!(!looks_binary("テキスト".as_bytes()));
    }

    #[test]
    fn 末尾の改行は元のファイルか_editorconfig_に従う() {
        assert!(dec(b"a\n").format.final_newline);
        assert!(!dec(b"a").format.final_newline);
        let ec = EditorConfig { final_newline: Some(true), ..Default::default() };
        assert!(decode(b"a", &ec).format.final_newline);
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("syake-file-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        v.sort();
        v
    }

    #[test]
    fn 置き換えて保存する() {
        let t = Tmp::new("replace");
        let p = t.0.join("a.txt");
        assert_eq!(write(&p, b"one").unwrap(), Method::Replace, "新しいファイル");
        assert_eq!(write(&p, b"two").unwrap(), Method::Replace);
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(entries(&t.0), vec!["a.txt"], "一時ファイルが残っていない");
    }

    #[cfg(unix)]
    #[test]
    fn 権限を保ち_リンク先に書き_ハードリンクはその場で書く() {
        use std::os::unix::fs::PermissionsExt;
        let t = Tmp::new("links");
        let p = t.0.join("a.sh");
        fs::write(&p, "x").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
        write(&p, b"y").unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o750);

        let link = t.0.join("link");
        std::os::unix::fs::symlink("a.sh", &link).unwrap();
        write(&link, b"via link").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "リンクは残る");
        assert_eq!(fs::read(&p).unwrap(), b"via link");

        let hard = t.0.join("hard");
        fs::hard_link(&p, &hard).unwrap();
        assert_eq!(write(&p, b"both").unwrap(), Method::InPlace);
        assert_eq!(fs::read(&hard).unwrap(), b"both", "ハードリンクが切れない");

        fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(write(&p, b"no").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[cfg(windows)]
    #[test]
    fn ハードリンクはその場で書き_読み取り専用は書かない() {
        let t = Tmp::new("links");
        let p = t.0.join("a.txt");
        fs::write(&p, "x").unwrap();
        let hard = t.0.join("hard");
        fs::hard_link(&p, &hard).unwrap();
        assert_eq!(write(&p, b"both").unwrap(), Method::InPlace);
        assert_eq!(fs::read(&hard).unwrap(), b"both");
        fs::remove_file(&hard).unwrap();
        assert_eq!(write(&p, b"one").unwrap(), Method::Replace);
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        assert_eq!(write(&p, b"no").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let mut perm = fs::metadata(&p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&p, perm).unwrap();
    }

    #[test]
    fn editorconfig_を読む() {
        let t = Tmp::new("ec");
        fs::write(
            t.0.join(".editorconfig"),
            "root = true\n[*.txt]\ncharset = utf-8-bom\nend_of_line = crlf\ninsert_final_newline = false\n",
        )
        .unwrap();
        let ec = EditorConfig::for_path(&t.0.join("new.txt"));
        assert_eq!(ec.new_file_format().label(), "UTF-8-BOM CRLF");
        assert!(!ec.new_file_format().final_newline);
        assert_eq!(EditorConfig::for_path(&t.0.join("x.rs")), EditorConfig::default());
        // tab_width と indent_size は、片方だけならもう片方を補う
        fs::write(
            t.0.join(".editorconfig"),
            "root = true\n[*.a]\nindent_size = 3\n[*.b]\nindent_style = tab\ntab_width = 4\n[*.c]\nindent_style = tab\n",
        )
        .unwrap();
        let get = |n: &str| {
            let ec = EditorConfig::for_path(&t.0.join(n));
            (ec.indent_tabs, ec.indent_size, ec.tab_width)
        };
        assert_eq!(get("x.a"), (None, Some(3), Some(3)));
        assert_eq!(get("x.b"), (Some(true), Some(4), Some(4)));
        assert_eq!(get("x.c"), (Some(true), None, None));
    }
}
