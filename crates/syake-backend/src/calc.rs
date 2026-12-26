//! 計算機（M-x calc、M-x quick-calc。同梱の拡張 `syake/calc`）の、式を読むことと計算。docs/concept-r4.md §5-25。
//!
//! 数は分数のまま持つので、`0.1 + 0.2` は 0.3、`1/3*3` は 1 になる。平方根、三角関数、対数など、分数で表せないものだけを
//! 倍精度（15 桁）で計算する。見せるときに、桁数に合わせて丸める。
//!
//! 式の書き方は emacs の calc に合わせた: `+ - * / % ^ !`、`2 pi` のような掛け算の省略、`f(x, y)`、`16#ff` と `0xff`、
//! 分数の `1:3`、計算機の一番上の数 `$`、その下 `$$`（`$2` とも）。

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{FromPrimitive, One, Signed, ToPrimitive, Zero};
use syake_i18n::tr;

pub type Num = BigRational;

/// 数の大きさの上限（ビット。およそ 2 万桁）。`9^9^9` のような式で、メモリと時間を使い切らないように
const MAX_BITS: u64 = 1 << 16;
/// 式の入れ子の深さの上限
const MAX_DEPTH: usize = 200;

type Res = Result<Num, String>;

fn too_big() -> String {
    tr!("The number is too large")
}

fn check(n: Num) -> Res {
    if n.numer().bits().max(n.denom().bits()) > MAX_BITS { Err(too_big()) } else { Ok(n) }
}

fn int(n: i64) -> Num {
    Num::from_integer(n.into())
}

/// 倍精度の数を、15 桁の 10 進数として読む（`sin(30 度)` の 0.49999999999999994 を 0.5 に）
fn real(x: f64) -> Res {
    if !x.is_finite() {
        return Err(tr!("The result is not a real number"));
    }
    let s = format!("{x:.14e}");
    parse_decimal(&s).ok_or_else(too_big)
}

fn float(n: &Num) -> Result<f64, String> {
    n.to_f64().filter(|x| x.is_finite()).ok_or_else(too_big)
}

fn pow10(n: u32) -> BigInt {
    BigInt::from(10).pow(n)
}

/// `12.5e-3` の形の数
fn parse_decimal(s: &str) -> Option<Num> {
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i64>().ok()?),
        None => (s, 0),
    };
    let (sign, mant) = mant.strip_prefix('-').map_or((1, mant), |m| (-1, m));
    let (a, b) = mant.split_once('.').unwrap_or((mant, ""));
    if (a.is_empty() && b.is_empty()) || !a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: BigInt = format!("{a}{b}").parse().ok()?;
    let e = exp - b.len() as i64;
    if e.unsigned_abs() > MAX_BITS / 4 {
        return None;
    }
    let p = pow10(e.unsigned_abs() as u32);
    let n = Num::from_integer(n * sign);
    Some(if e >= 0 { n * Num::from_integer(p) } else { n / Num::from_integer(p) })
}

/// 基数の付いた整数（`16#ff`、`0xff`）
fn parse_radix(s: &str) -> Option<Num> {
    let (radix, digits) = match s.split_once('#') {
        Some((r, d)) => (r.parse::<u32>().ok()?, d),
        None => {
            let r = match s.get(..2)?.to_ascii_lowercase().as_str() {
                "0x" => 16,
                "0b" => 2,
                "0o" => 8,
                _ => return None,
            };
            (r, &s[2..])
        }
    };
    if !(2..=36).contains(&radix) || digits.is_empty() {
        return None;
    }
    BigInt::parse_bytes(digits.to_ascii_lowercase().as_bytes(), radix).map(Num::from_integer)
}

/// 数だけの文字列（打ちかけの数や、`"7/2"` の形で持っている数）
pub fn parse_number(s: &str) -> Option<Num> {
    let s = s.trim().replace('_', "");
    if let Some((a, b)) = s.split_once(['/', ':']) {
        let (a, b): (BigInt, BigInt) = (a.parse().ok()?, b.parse().ok()?);
        return (!b.is_zero()).then(|| Num::new(a, b));
    }
    if let Some(n) = s.strip_prefix('-').and_then(parse_radix) {
        return Some(-n);
    }
    parse_radix(&s).or_else(|| parse_decimal(&s))
}

/// 拡張に渡す形（`7/2`、`3`。丸めない）
pub fn exact(n: &Num) -> String {
    n.to_string()
}

// ---------------------------------------------------------------------------
// 計算
// ---------------------------------------------------------------------------

fn whole(n: &Num) -> Result<BigInt, String> {
    if n.is_integer() { Ok(n.to_integer()) } else { Err(tr!("Not an integer: {n}", n = brief(n))) }
}

fn small(n: &Num, max: i64) -> Result<i64, String> {
    whole(n)?.to_i64().filter(|k| k.abs() <= max).ok_or_else(too_big)
}

fn brief(n: &Num) -> String {
    format(n, &Format::default())
}

fn divide(a: &Num, b: &Num) -> Res {
    if b.is_zero() { Err(tr!("Division by zero")) } else { check(a / b) }
}

fn power(a: &Num, b: &Num) -> Res {
    if b.is_integer() {
        if a.is_zero() && b.is_negative() {
            return Err(tr!("Division by zero"));
        }
        if a.is_zero() || a.is_one() || (-a).is_one() {
            let odd = b.to_integer().is_odd();
            return Ok(if b.is_zero() || (!odd && !a.is_zero()) { int(1) } else { a.clone() });
        }
        let n = b.to_integer().to_i64().filter(|n| n.unsigned_abs() <= MAX_BITS).ok_or_else(too_big)?;
        let bits = a.numer().bits().max(a.denom().bits());
        if bits.saturating_sub(1).saturating_mul(n.unsigned_abs()) > MAX_BITS {
            return Err(too_big());
        }
        let k = n.unsigned_abs() as u32;
        let r = Num::new(a.numer().pow(k), a.denom().pow(k));
        return Ok(if n < 0 { r.recip() } else { r });
    }
    // 平方根が分数で表せれば、丸めない（`4^0.5` は 2）
    if *b == Num::new(1.into(), 2.into()) {
        return sqrt(a);
    }
    real(float(a)?.powf(float(b)?))
}

fn sqrt(a: &Num) -> Res {
    if a.is_negative() {
        return Err(tr!("The result is not a real number"));
    }
    let (n, d) = (a.numer().sqrt(), a.denom().sqrt());
    if &(&n * &n) == a.numer() && &(&d * &d) == a.denom() {
        return Ok(Num::new(n, d));
    }
    real(float(a)?.sqrt())
}

fn factorial(a: &Num) -> Res {
    let n = small(a, 100_000)?;
    if n < 0 {
        return Err(tr!("The factorial needs an integer that is not negative"));
    }
    let mut out = BigInt::one();
    for k in 2..=n {
        out *= k;
        if out.bits() > MAX_BITS {
            return Err(too_big());
        }
    }
    Ok(Num::from_integer(out))
}

fn choose(n: &Num, k: &Num, order: bool) -> Res {
    let (n, k) = (small(n, 1_000_000)?, small(k, 100_000)?);
    if k < 0 || n < 0 || k > n {
        return Ok(int(0));
    }
    let k = if order { k } else { k.min(n - k) };
    let mut out = BigInt::one();
    for i in 0..k {
        out *= n - i;
        if !order {
            out /= i + 1;
        }
        if out.bits() > MAX_BITS {
            return Err(too_big());
        }
    }
    Ok(Num::from_integer(out))
}

/// 角度の単位
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Angle {
    #[default]
    Deg,
    Rad,
}

fn trig(name: &str, a: &Num, angle: Angle) -> Res {
    // 90 度の倍数は、ちょうどの値にする
    if angle == Angle::Deg && (a / int(90)).is_integer() {
        let q = (a / int(90)).to_integer().mod_floor(&4.into()).to_i64().expect("0〜3");
        return match (name, q) {
            ("sin", 0 | 2) | ("cos", 1 | 3) | ("tan", 0 | 2) => Ok(int(0)),
            ("sin", 1) | ("cos", 0) => Ok(int(1)),
            ("tan", _) => Err(tr!("The result is not a real number")),
            _ => Ok(int(-1)),
        };
    }
    let x = match angle {
        // 大きな角度でも桁が落ちないように、先に 1 周の中にする
        Angle::Deg => float(&(a - (a / int(360)).floor() * int(360)))?.to_radians(),
        Angle::Rad => float(a)?,
    };
    let y = match name {
        "sin" => x.sin(),
        "cos" => x.cos(),
        _ => x.tan(),
    };
    // sin(pi) などの、丸めの残り（円周率も 15 桁なので）
    if y.abs() < 1e-14 && x.abs() > 1.0 { Ok(int(0)) } else { real(y) }
}

fn arc(name: &str, a: &Num, angle: Angle) -> Res {
    let x = float(a)?;
    let y = match name {
        "asin" => x.asin(),
        "acos" => x.acos(),
        _ => x.atan(),
    };
    real(if angle == Angle::Deg { y.to_degrees() } else { y })
}

fn log(a: &Num, base: Option<&Num>) -> Res {
    if !a.is_positive() || base.is_some_and(|b| !b.is_positive() || b.is_one()) {
        return Err(tr!("The result is not a real number"));
    }
    // 大きな整数でも計算できるように、ビット数で分ける
    let ln = |n: &Num| -> Result<f64, String> {
        let big = |i: &BigInt| {
            let drop = i.bits().saturating_sub(1000);
            (i >> drop).to_f64().unwrap_or(f64::MAX).ln() + drop as f64 * std::f64::consts::LN_2
        };
        Ok(if n.numer().bits().max(n.denom().bits()) > 900 { big(n.numer()) - big(n.denom()) } else { float(n)?.ln() })
    };
    let Some(b) = base else { return real(ln(a)?) };
    let y = ln(a)? / ln(b)?;
    // ちょうど割り切れるなら、ちょうどの値に（log10(1000) は 3）
    let k = y.round();
    if (y - k).abs() < 1e-9 && k.abs() < 1e6 && power(b, &int(k as i64)).is_ok_and(|p| p == *a) {
        return Ok(int(k as i64));
    }
    real(y)
}

/// 関数の名前と、引数の数（多くてもよければ usize::MAX まで）
const FUNCTIONS: &[(&str, usize, usize)] = &[
    ("abs", 1, 1),
    ("acos", 1, 1),
    ("and", 2, 2),
    ("asin", 1, 1),
    ("atan", 1, 1),
    ("cbrt", 1, 1),
    ("ceil", 1, 1),
    ("choose", 2, 2),
    ("cos", 1, 1),
    ("deg", 1, 1),
    ("exp", 1, 1),
    ("fact", 1, 1),
    ("floor", 1, 1),
    ("frac", 1, 1),
    ("gcd", 2, usize::MAX),
    ("idiv", 2, 2),
    ("inv", 1, 1),
    ("lcm", 2, usize::MAX),
    ("ln", 1, 1),
    ("log", 1, 2),
    ("log10", 1, 1),
    ("log2", 1, 1),
    ("max", 1, usize::MAX),
    ("mean", 1, usize::MAX),
    ("min", 1, usize::MAX),
    ("mod", 2, 2),
    ("neg", 1, 1),
    ("not", 1, 1),
    ("or", 2, 2),
    ("perm", 2, 2),
    ("rad", 1, 1),
    ("round", 1, 2),
    ("shl", 2, 2),
    ("shr", 2, 2),
    ("sign", 1, 1),
    ("sin", 1, 1),
    ("sqrt", 1, 1),
    ("sum", 1, usize::MAX),
    ("tan", 1, 1),
    ("trunc", 1, 1),
    ("xor", 2, 2),
];

/// 名前の決まった演算（`+` などと、式の中の関数）
pub fn apply(name: &str, args: &[Num], angle: Angle) -> Res {
    if let [a, b] = args {
        match name {
            "+" => return check(a + b),
            "-" => return check(a - b),
            "*" => return check(a * b),
            "/" => return divide(a, b),
            "^" => return power(a, b),
            "%" => return modulo(a, b),
            _ => {}
        }
    }
    let Some((_, min, max)) = FUNCTIONS.iter().find(|f| f.0 == name) else {
        return Err(tr!("No function named {name}", name));
    };
    if args.len() < *min || args.len() > *max {
        return Err(tr!("Wrong number of arguments: {name}", name));
    }
    let a = &args[0];
    let bits = |f: fn(BigInt, BigInt) -> BigInt| Ok(Num::from_integer(f(whole(a)?, whole(&args[1])?)));
    let shift = |n: i64| -> Res {
        let v = whole(a)?;
        if v.bits().saturating_add(n.max(0) as u64) > MAX_BITS {
            return Err(too_big());
        }
        Ok(Num::from_integer(if n >= 0 { v << n } else { v >> -n }))
    };
    let pi = || Num::from_f64(std::f64::consts::PI).expect("有限");
    match name {
        "abs" => Ok(a.abs()),
        "neg" => Ok(-a),
        "inv" => divide(&int(1), a),
        "sign" => Ok(a.signum()),
        "floor" => Ok(a.floor()),
        "ceil" => Ok(a.ceil()),
        "trunc" => Ok(a.trunc()),
        "frac" => Ok(a.fract()),
        "round" => match args.get(1) {
            None => Ok(a.round()),
            Some(n) => {
                let n = small(n, 10_000)?;
                let p = Num::from_integer(pow10(n.unsigned_abs() as u32));
                let p = if n < 0 { p.recip() } else { p };
                Ok((a * &p).round() / p)
            }
        },
        "sqrt" => sqrt(a),
        "cbrt" => real(float(a)?.cbrt()),
        "exp" => real(float(a)?.exp()),
        "ln" => log(a, None),
        "log10" => log(a, Some(&int(10))),
        "log2" => log(a, Some(&int(2))),
        // 底が無ければ 10（emacs の calc の H L と同じ。数学の本の log は、分野で違う）
        "log" => log(a, Some(args.get(1).unwrap_or(&int(10)))),
        "sin" | "cos" | "tan" => trig(name, a, angle),
        "asin" | "acos" | "atan" => arc(name, a, angle),
        "deg" => check(a * int(180) / pi()).and_then(|n| real(float(&n)?)),
        "rad" => check(a * pi() / int(180)).and_then(|n| real(float(&n)?)),
        "fact" => factorial(a),
        "choose" => choose(a, &args[1], false),
        "perm" => choose(a, &args[1], true),
        "gcd" | "lcm" => {
            let mut out = whole(a)?;
            for b in &args[1..] {
                let b = whole(b)?;
                out = if name == "gcd" { out.gcd(&b) } else { out.lcm(&b) };
            }
            check(Num::from_integer(out))
        }
        "min" => Ok(args.iter().min().expect("ある").clone()),
        "max" => Ok(args.iter().max().expect("ある").clone()),
        "sum" | "mean" => {
            let mut s = int(0);
            for n in args {
                s = check(s + n)?;
            }
            if name == "mean" { check(s / int(args.len() as i64)) } else { Ok(s) }
        }
        "mod" => modulo(a, &args[1]),
        "idiv" => Ok(divide(a, &args[1])?.floor()),
        "and" => bits(|a, b| a & b),
        "or" => bits(|a, b| a | b),
        "xor" => bits(|a, b| a ^ b),
        "not" => Ok(Num::from_integer(-whole(a)? - 1)),
        "shl" => shift(small(&args[1], MAX_BITS as i64)?),
        "shr" => shift(-small(&args[1], MAX_BITS as i64)?),
        _ => Err(tr!("No function named {name}", name)),
    }
}

fn modulo(a: &Num, b: &Num) -> Res {
    let q = divide(a, b)?.floor();
    check(a - b * q)
}

// ---------------------------------------------------------------------------
// 式
// ---------------------------------------------------------------------------

/// 式 `text` を計算する。`stack` は計算機の数（一番上が先頭。`$` で使う）
pub fn eval(text: &str, stack: &[Num], angle: Angle) -> Res {
    // 全角の数字と記号も読む（日本語の入力のまま打っても計算できるように）
    let text: String = text
        .chars()
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{3000}' => ' ',
            '×' | '⋅' => '*',
            '÷' => '/',
            '−' => '-',
            c => c,
        })
        .collect();
    let mut p = Parser { s: &text, pos: 0, stack, angle, depth: 0 };
    let n = p.sum()?;
    p.space();
    match p.peek() {
        None => Ok(n),
        Some(c) => Err(tr!("Cannot read the expression at {what}", what = c)),
    }
}

struct Parser<'a> {
    s: &'a str,
    pos: usize,
    stack: &'a [Num],
    angle: Angle,
    depth: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn space(&mut self) {
        self.pos += self.rest().len() - self.rest().trim_start().len();
    }

    /// 次が `t` なら読む
    fn eat(&mut self, t: &str) -> bool {
        self.space();
        let ok = self.rest().starts_with(t);
        if ok {
            self.pos += t.len();
        }
        ok
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { Err(tr!("The expression is nested too deeply")) } else { Ok(()) }
    }

    fn sum(&mut self) -> Res {
        self.deeper()?;
        let mut a = self.product()?;
        loop {
            let op = if self.eat("+") {
                "+"
            } else if self.eat("-") {
                "-"
            } else {
                break;
            };
            a = apply(op, &[a, self.product()?], self.angle)?;
        }
        self.depth -= 1;
        Ok(a)
    }

    fn product(&mut self) -> Res {
        let mut a = self.unary()?;
        loop {
            let op = if self.rest().trim_start().starts_with("**") {
                break;
            } else if self.eat("*") {
                "*"
            } else if self.eat("/") {
                "/"
            } else if self.eat("%") {
                "%"
            } else if self.eat("\\") {
                "idiv"
            } else {
                // 掛け算の省略（`2 pi`、`3(4+5)`）。数どうしは、打ち間違いかもしれないので読まない
                self.space();
                match self.peek() {
                    Some(c) if c == '(' || c == '$' || c.is_alphabetic() => {
                        a = apply("*", &[a, self.power()?], self.angle)?;
                        continue;
                    }
                    _ => break,
                }
            };
            a = apply(op, &[a, self.unary()?], self.angle)?;
        }
        Ok(a)
    }

    /// 符号（`-2^2` は -4）
    fn unary(&mut self) -> Res {
        self.deeper()?;
        let n = if self.eat("-") {
            Ok(-self.unary()?)
        } else if self.eat("+") {
            self.unary()
        } else {
            self.power()
        };
        self.depth -= 1;
        n
    }

    fn power(&mut self) -> Res {
        let mut a = self.atom()?;
        while self.eat("!") {
            a = factorial(&a)?;
        }
        if self.eat("^") || self.eat("**") {
            // 右から（`2^3^2` は 512）
            let b = self.unary()?;
            a = power(&a, &b)?;
        }
        Ok(a)
    }

    fn atom(&mut self) -> Res {
        self.space();
        let Some(c) = self.peek() else { return Err(tr!("The expression ends in the middle")) };
        if self.eat("(") {
            let n = self.sum()?;
            // 終わりの閉じ括弧は省ける
            self.space();
            if !self.eat(")") && self.peek().is_some() {
                return Err(tr!("Cannot read the expression at {what}", what = self.peek().unwrap_or(' ')));
            }
            return Ok(n);
        }
        if c == '$' {
            let n = self.rest().len() - self.rest().trim_start_matches('$').len();
            self.pos += n;
            let d = self.rest().bytes().take_while(u8::is_ascii_digit).count();
            let k = if n == 1 && d > 0 { self.rest()[..d].parse().unwrap_or(usize::MAX) } else { n };
            self.pos += if n == 1 { d } else { 0 };
            let top = k.checked_sub(1).and_then(|i| self.stack.get(i));
            return top.cloned().ok_or_else(|| tr!("There are not enough numbers on the stack"));
        }
        if c.is_ascii_digit() || c == '.' {
            return self.number();
        }
        if c.is_alphabetic() || c == 'π' {
            let n = self.rest().find(|c: char| !c.is_alphanumeric()).unwrap_or(self.rest().len());
            let name = self.rest()[..n].to_lowercase();
            self.pos += n;
            if FUNCTIONS.iter().any(|f| f.0 == name) && self.eat("(") {
                let mut args = vec![self.sum()?];
                while self.eat(",") {
                    args.push(self.sum()?);
                }
                self.space();
                if !self.eat(")") && self.peek().is_some() {
                    return Err(tr!("Cannot read the expression at {what}", what = self.peek().unwrap_or(' ')));
                }
                return apply(&name, &args, self.angle);
            }
            return match name.as_str() {
                "pi" | "π" => real(std::f64::consts::PI),
                "e" => real(std::f64::consts::E),
                "phi" => real(std::f64::consts::GOLDEN_RATIO),
                _ => Err(tr!("Unknown name: {name}", name)),
            };
        }
        Err(tr!("Cannot read the expression at {what}", what = c))
    }

    fn number(&mut self) -> Res {
        let b = self.rest().as_bytes();
        let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit() || **c == b'_').count();
        let mut n = digits(0);
        let radix =
            (b.first() == Some(&b'0') && b.get(1).is_some_and(|c| b"xXbBoO".contains(c))) || b.get(n) == Some(&b'#');
        if radix {
            let from = if b.get(n) == Some(&b'#') { n + 1 } else { 2 };
            n = from + b[from..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
        } else if b.get(n) == Some(&b':') && digits(n + 1) > 0 {
            n += 1 + digits(n + 1);
        } else {
            if b.get(n) == Some(&b'.') {
                n += 1 + digits(n + 1);
            }
            // 指数（後ろが数でなければ、`2e` の e は名前）
            if b.get(n).is_some_and(|c| matches!(c, b'e' | b'E')) {
                let sign = usize::from(b.get(n + 1).is_some_and(|c| matches!(c, b'+' | b'-')));
                let d = digits(n + 1 + sign);
                n += if d > 0 { 1 + sign + d } else { 0 };
            }
        }
        let word = self.rest()[..n].to_string();
        self.pos += n;
        let num = parse_number(&word).ok_or_else(|| tr!("Cannot read the number: {text}", text = word))?;
        check(num)
    }
}

// ---------------------------------------------------------------------------
// 見せる
// ---------------------------------------------------------------------------

/// 数の見せ方
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub radix: u32,
    /// 見せる桁数（整数は、すべての桁を見せる）
    pub digits: usize,
    /// 3 桁ごとに `,` で区切る（10 進のほかは 4 桁ごとに `_`）
    pub group: bool,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Normal,
    /// 小数点の後の桁数を決める
    Fix(usize),
    /// `1.5e3`
    Sci,
    /// 分数（`1:3`）
    Frac,
}

impl Default for Format {
    fn default() -> Self {
        Self { radix: 10, digits: 12, group: false, style: Style::Normal }
    }
}

fn grouped(s: &str, n: usize, sep: char) -> String {
    let len = s.chars().count();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(n) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

pub fn format(n: &Num, f: &Format) -> String {
    let sign = if n.is_negative() { "-" } else { "" };
    let a = n.abs();
    let group = |s: &str| match (f.group, f.radix) {
        (false, _) => s.to_string(),
        (true, 10) => grouped(s, 3, ','),
        (true, _) => grouped(s, 4, '_'),
    };
    let prefix = if f.radix == 10 { String::new() } else { format!("{}#", f.radix) };
    let digits = |i: &BigInt| i.to_str_radix(f.radix).to_uppercase();
    match f.style {
        Style::Normal if a.is_integer() => return format!("{sign}{prefix}{}", group(&digits(&a.to_integer()))),
        Style::Frac => {
            let top = format!("{sign}{prefix}{}", group(&digits(a.numer())));
            return if a.is_integer() { top } else { format!("{top}:{}", group(&digits(a.denom()))) };
        }
        Style::Fix(places) => {
            let p = BigInt::from(f.radix).pow(places as u32);
            let v = (a * Num::from_integer(p)).round().to_integer();
            let zero = v.is_zero();
            let s = format!("{:0>w$}", digits(&v), w = places + 1);
            let (i, d) = s.split_at(s.len() - places);
            let dot = if places > 0 { "." } else { "" };
            return format!("{}{prefix}{}{dot}{d}", if zero { "" } else { sign }, group(i));
        }
        _ => {}
    }
    if a.is_zero() {
        return "0".into();
    }
    // 一番上の桁の位置（10^e <= a < 10^(e+1)）
    let radix = Num::from_integer(f.radix.into());
    let scale = |e: i64| radix.pow(e as i32);
    let bits = a.numer().bits() as f64 - a.denom().bits() as f64;
    let mut e = (bits * 2f64.ln() / f64::from(f.radix).ln()).floor() as i64 - 1;
    while scale(e + 1) <= a {
        e += 1;
    }
    let want = f.digits.max(1) as i64;
    let mut v = (&a * scale(want - 1 - e)).round().to_integer();
    // 9.99… が 10 に繰り上がった
    if Num::from_integer(v.clone()) >= scale(want) {
        v /= f.radix;
        e += 1;
    }
    let s = digits(&v);
    let s = s.trim_end_matches('0');
    if f.style == Style::Sci || e < -5 || e >= want {
        let (i, d) = s.split_at(1);
        return format!("{sign}{prefix}{i}{}{d}e{e}", if d.is_empty() { "" } else { "." });
    }
    if e < 0 {
        return format!("{sign}{prefix}0.{}{s}", "0".repeat((-e - 1) as usize));
    }
    let i = e as usize + 1;
    if s.len() <= i {
        return format!("{sign}{prefix}{}", group(&format!("{s:0<i$}")));
    }
    format!("{sign}{prefix}{}.{}", group(&s[..i]), &s[i..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> String {
        eval(s, &[int(7), int(2)], Angle::Deg).map_or_else(|e| format!("! {e}"), |n| brief(&n))
    }

    #[test]
    fn 式を計算する() {
        for (s, want) in [
            ("1 + 2 * 3", "7"),
            ("(1 + 2) * 3", "9"),
            ("0.1 + 0.2", "0.3"),
            ("1/3", "0.333333333333"),
            ("1/3*3", "1"),
            ("2/3", "0.666666666667"),
            ("-2^2", "-4"),
            ("2^3^2", "512"),
            ("2**10", "1024"),
            ("2^-1", "0.5"),
            ("5!", "120"),
            ("7 % 3", "1"),
            ("-7 % 3", "2"),
            ("7 \\ 2", "3"),
            ("2 pi", "6.28318530718"),
            ("2(3+4)", "14"),
            ("$ + $$", "9"),
            ("$1 - $2", "5"),
            ("0xff + 16#1 + 0b11", "259"),
            ("1:3 + 1:6", "0.5"),
            ("1_000 * 2", "2000"),
            ("1.5e3", "1500"),
            ("1e-10", "1e-10"),
            ("１＋２×３", "7"),
            ("(1+2", "3"),
            ("2^100", "1267650600228229401496703205376"),
        ] {
            assert_eq!(ev(s), want, "{s}");
        }
    }

    #[test]
    fn 関数を計算する() {
        for (s, want) in [
            ("sqrt(16)", "4"),
            ("sqrt(2)", "1.41421356237"),
            ("sqrt(2)^2", "2"),
            ("sin(30)", "0.5"),
            ("cos(90)", "0"),
            ("tan(45)", "1"),
            ("asin(1)", "90"),
            ("ln(e)", "1"),
            ("log10(1000)", "3"),
            ("log(8, 2)", "3"),
            ("log2(2^1000)", "1000"),
            ("round(2.345, 2)", "2.35"),
            ("round(-2.5)", "-3"),
            ("gcd(12, 18, 27)", "3"),
            ("lcm(4, 6)", "12"),
            ("max(1, 3, 2)", "3"),
            ("mean(1, 2)", "1.5"),
            ("choose(5, 2)", "10"),
            ("perm(5, 2)", "20"),
            ("xor(5, 1)", "4"),
            ("shl(1, 8)", "256"),
            ("not(0)", "-1"),
            ("rad(180)", "3.14159265359"),
        ] {
            assert_eq!(ev(s), want, "{s}");
        }
        let r = |s: &str| brief(&eval(s, &[], Angle::Rad).unwrap());
        assert_eq!(
            (r("sin(pi)").as_str(), r("cos(pi)").as_str(), r("atan(1)*4").as_str()),
            ("0", "-1", "3.14159265359")
        );
    }

    #[test]
    fn 誤りと大きすぎる数を断る() {
        for s in [
            "",
            "1 +",
            "1 / 0",
            "sqrt(-1)",
            "foo",
            "foo(1)",
            "1 2",
            "9^9^9",
            "100000!",
            "2^2^40",
            "sin()",
            "1)",
            "ln(0)",
            "1.2.3",
            "and(1.5, 1)",
            "$3",
            "1e99999999",
        ] {
            assert!(ev(s).starts_with('!'), "{s}: {}", ev(s));
        }
        assert!(ev(&"(".repeat(5000)).starts_with('!'));
        assert!(ev(&"-".repeat(100_000)).starts_with('!'));
        assert!(ev(&format!("1{}", "0".repeat(100_000))).starts_with('!'));
    }

    #[test]
    fn 数を見せる() {
        let f = |s: &str, f: Format| format(&eval(s, &[], Angle::Deg).unwrap(), &f);
        let d = Format::default;
        assert_eq!(f("1234567.891", Format { group: true, ..d() }), "1,234,567.891");
        assert_eq!(f("-255", Format { radix: 16, ..d() }), "-16#FF");
        assert_eq!(f("65535*16", Format { radix: 16, group: true, ..d() }), "16#F_FFF0");
        assert_eq!(f("0.5", Format { radix: 2, ..d() }), "2#0.1");
        assert_eq!(f("2/3", Format { style: Style::Fix(2), ..d() }), "0.67");
        assert_eq!(f("-0.001", Format { style: Style::Fix(2), ..d() }), "0.00");
        assert_eq!(f("5", Format { style: Style::Fix(0), ..d() }), "5");
        assert_eq!(f("1234", Format { style: Style::Sci, ..d() }), "1.234e3");
        assert_eq!(f("-4/6", Format { style: Style::Frac, ..d() }), "-2:3");
        assert_eq!(f("0.99999", Format { digits: 3, ..d() }), "1");
        assert_eq!(f("1000000.5", Format { digits: 3, ..d() }), "1e6");
        assert_eq!(f("0.0001", d()), "0.0001");
        for s in ["7/2", "-3", "16#ff", "-0x10", "1.5e2", "1_000", "1:3"] {
            let n = parse_number(s).unwrap();
            assert_eq!(parse_number(&exact(&n)), Some(n), "{s}");
        }
        assert!(parse_number("x").is_none() && parse_number("1/0").is_none() && parse_number("").is_none());
    }
}
