//! More functions: distributions and tests, engineering, databases, finance, and those that
//! answer with a list.

#![allow(clippy::excessive_precision, clippy::inconsistent_digit_grouping)]

use std::cmp::Ordering;
use std::rc::Rc;

use crate::engine::{col_name, compare, parse_value, quote_sheet, Criterion, ErrorKind, Expr, Value};
use crate::eval::{Arg, Eval, Grid, EMPTY};
use crate::functions::{num, percentile, truth};
use crate::numfmt;

type Out<T> = Result<T, ErrorKind>;

const VALUE: ErrorKind = ErrorKind::Value;
const NUM: ErrorKind = ErrorKind::Num;

/// How many arguments a function of single values takes; `None`: it is none of those here.
pub fn takes(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "ACOSH" | "ASINH" | "ATANH" | "ACOT" | "ACOTH" | "COT" | "COTH" | "CSC" | "CSCH" | "SEC" | "SECH" | "SQRTPI" | "FACTDOUBLE" | "GAMMA" | "GAMMALN" | "GAMMALN.PRECISE" | "GAUSS" | "PHI" | "FISHER"
        | "FISHERINV" | "NORMSDIST" | "NORMSINV" | "NORM.S.INV" | "ERF.PRECISE" | "ERFC" | "ERFC.PRECISE" | "ARABIC" | "ROT13" | "LENB" | "ASC" | "DBCS" | "JIS" | "ENCODEURL" | "ERROR.TYPE" | "ERRORTYPE"
        | "ISLEAPYEAR" | "DAYSINMONTH" | "DAYSINYEAR" | "WEEKSINYEAR" | "EASTERSUNDAY" | "BIN2DEC" | "HEX2DEC" | "OCT2DEC" => (1, 1),
        "ERF" | "NORM.S.DIST" | "CEILING.PRECISE" | "FLOOR.PRECISE" | "ISO.CEILING" | "DOLLAR" | "ROMAN" | "DELTA" | "GESTEP" | "LEFTB" | "RIGHTB" | "BIN2HEX" | "BIN2OCT" | "DEC2BIN" | "DEC2HEX" | "DEC2OCT"
        | "HEX2BIN" | "HEX2OCT" | "OCT2BIN" | "OCT2HEX" => (1, 2),
        "COMBINA" | "PERMUTATIONA" | "BITAND" | "BITOR" | "BITXOR" | "BITLSHIFT" | "BITRSHIFT" | "T.DIST.2T" | "T.DIST.RT" | "T.INV" | "T.INV.2T" | "TINV" | "CHISQ.DIST.RT" | "CHIDIST" | "CHISQ.INV" | "CHISQINV"
        | "CHISQ.INV.RT" | "CHIINV" | "EFFECT" | "NOMINAL" | "DECIMAL" | "DOLLARDE" | "DOLLARFR" => (2, 2),
        "CHISQDIST" | "POISSON" | "POISSON.DIST" | "BASE" => (2, 3),
        "NUMBERVALUE" => (1, 3),
        "LOGNORMDIST" => (1, 4),
        "LOGINV" => (1, 3),
        "NORM.INV" | "NORMINV" | "LOGNORM.INV" | "T.DIST" | "TDIST" | "CHISQ.DIST" | "F.DIST.RT" | "FDIST" | "F.INV" | "F.INV.RT" | "FINV" | "GAMMA.INV" | "GAMMAINV" | "BINOM.INV" | "CRITBINOM"
        | "NEGBINOMDIST" | "EXPON.DIST" | "EXPONDIST" | "CONFIDENCE" | "CONFIDENCE.NORM" | "CONFIDENCE.T" | "STANDARDIZE" | "CONVERT" | "MIDB" | "WEEKS" | "MONTHS" | "YEARS" | "RRI" | "PDURATION" => (3, 3),
        "F.DIST" | "BINOM.DIST.RANGE" | "B" => (3, 4),
        "NORM.DIST" | "NORMDIST" | "LOGNORM.DIST" | "BINOM.DIST" | "BINOMDIST" | "NEGBINOM.DIST" | "WEIBULL" | "WEIBULL.DIST" | "GAMMA.DIST" | "SYD" | "ISPMT" => (4, 4),
        "GAMMADIST" => (3, 4),
        "BETA.INV" | "BETAINV" | "EUROCONVERT" => (3, 5),
        "BETA.DIST" => (4, 6),
        "BETADIST" => (3, 6),
        "HYPGEOM.DIST" => (5, 5),
        "HYPGEOMDIST" | "DB" | "DDB" => (4, 5),
        "VDB" => (5, 7),
        "CUMIPMT" | "CUMPRINC" => (6, 6),
        "DISC" | "INTRATE" | "RECEIVED" => (4, 5),
        "TBILLEQ" | "TBILLPRICE" | "TBILLYIELD" => (3, 3),
        _ => return None,
    })
}

/// Whether what is in the arguments is asked for as a list, in any formula.
pub fn takes_list(name: &str) -> bool {
    answers_list(name)
        || matches!(
            name,
            "COVAR" | "COVARIANCE.P" | "COVARIANCE.S" | "PEARSON" | "STEYX" | "PROB" | "T.TEST" | "TTEST" | "F.TEST" | "FTEST" | "CHISQ.TEST" | "CHITEST" | "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2" | "SERIESSUM" | "MDETERM" | "XNPV" | "XIRR" | "MIRR"
        )
}

/// Those that come to several values.
pub fn answers_list(name: &str) -> bool {
    matches!(
        name,
        "ANCHORARRAY" | "TRANSPOSE" | "MMULT" | "MINVERSE" | "MUNIT" | "FREQUENCY" | "MODE.MULT" | "SORT" | "SORTBY" | "UNIQUE" | "FILTER" | "SEQUENCE" | "RANDARRAY" | "LINEST" | "LOGEST" | "TREND" | "GROWTH" | "VSTACK" | "HSTACK" | "TAKE" | "DROP"
            | "CHOOSECOLS" | "CHOOSEROWS" | "TOCOL" | "TOROW" | "WRAPROWS" | "WRAPCOLS" | "TEXTSPLIT"
    )
}

/// Whether the call is one that can be answered: `CELL` knows more questions elsewhere.
pub(crate) fn answers(name: &str, args: &[Expr]) -> bool {
    name != "CELL" || matches!(args.first(), Some(Expr::Str(s)) if CELL.contains(&s.to_uppercase().as_str()))
}

/// What a formula typed at `at` that comes to several values comes to: rows, columns and
/// the values.
pub fn spread(wb: &crate::workbook::Workbook, values: &[std::collections::BTreeMap<String, Value>], sheet: usize, at: crate::engine::Pos, raw: &str) -> Option<(u32, u32, Vec<Value>)> {
    let body = raw.trim_start().strip_prefix('=')?;
    if !answers_list(body.split('(').next()?.trim().to_uppercase().as_str()) && !matches!(&crate::engine::formula_pieces(body.trim())[..], [crate::engine::Piece::Ref { .. }, crate::engine::Piece::Text(t)] if t == "#") {
        return None;
    }
    let (rows, cols, v) = crate::eval::with_values(wb, values, None, |ev| ev.work_out_list(body, crate::engine::Key::at(sheet as u16, at)))?;
    let fits = at.row as usize + rows <= crate::engine::MAX_ROWS as usize + 1 && at.col as usize + cols <= crate::engine::MAX_COLS as usize;
    fits.then_some((rows as u32, cols as u32, v))
}

const CELL: [&str; 6] = ["ADDRESS", "COL", "CONTENTS", "ROW", "SHEET", "TYPE"];

/// Whether argument `i` is asked where it is, not what it holds.
pub(crate) fn asks_place(name: &str, args: &[Expr], i: usize) -> bool {
    match name {
        "FORMULATEXT" | "SHEET" | "SHEETS" | "AREAS" | "ISREF" => true,
        "CELL" => i == 1 && !matches!(args.first(), Some(Expr::Str(s)) if matches!(s.to_uppercase().as_str(), "CONTENTS" | "TYPE")),
        _ => false,
    }
}

fn finite(n: f64) -> Out<Value> {
    if n.is_finite() { Ok(Value::Number(n)) } else { Err(NUM) }
}

fn word(v: &Value) -> Out<String> {
    if let Value::Error(k) = v { Err(*k) } else { Ok(v.to_text()) }
}

/* ── gamma, beta and what is made of them ───────────────────── */

/// The logarithm of the gamma function above 0 (Lanczos).
fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 14] = [
        57.1562356658629235, -59.5979603554754912, 14.1360979747417471, -0.491913816097620199, 0.339946499848118887e-4, 0.465236289270485756e-4, -0.983744753048795646e-4, 0.158088703224912494e-3, -0.210264441724104883e-3,
        0.217439618115212643e-3, -0.164318106536763890e-3, 0.844182239838527433e-4, -0.261908384015814087e-4, 0.368991826595316234e-5,
    ];
    let t = x + 5.242_187_5;
    let t = (x + 0.5) * t.ln() - t;
    let (mut y, mut s) = (x, 0.999999999999997092);
    for c in C {
        y += 1.0;
        s += c / y;
    }
    t + (2.5066282746310005 * s / x).ln()
}

fn gamma(x: f64) -> Out<f64> {
    if x <= 0.0 && x.fract() == 0.0 {
        return Err(NUM);
    }
    if x > 0.0 && x.fract() == 0.0 && x < 171.0 {
        return Ok((1..x as u64).map(|i| i as f64).product());
    }
    if x < 0.5 {
        return Ok(std::f64::consts::PI / ((std::f64::consts::PI * x).sin() * gamma(1.0 - x)?));
    }
    Ok(ln_gamma(x).exp())
}

fn ln_choose(n: f64, k: f64) -> f64 {
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

/// The lower and the upper part of the incomplete gamma function, together 1.
fn parts(a: f64, x: f64) -> (f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0);
    }
    let lead = (a * x.ln() - x - ln_gamma(a)).exp();
    if x < a + 1.0 {
        let (mut term, mut sum, mut n) = (1.0 / a, 1.0 / a, a);
        for _ in 0..100_000 {
            n += 1.0;
            term *= x / n;
            sum += term;
            if term < sum * 1e-17 {
                break;
            }
        }
        let p = (sum * lead).min(1.0);
        return (p, 1.0 - p);
    }
    const TINY: f64 = 1e-300;
    let mut b = x + 1.0 - a;
    let mut c = 1.0 / TINY;
    let mut d = 1.0 / b;
    let mut h = d;
    for i in 1..100_000 {
        let an = -(i as f64) * (i as f64 - a);
        b += 2.0;
        d = an * d + b;
        d = 1.0 / if d.abs() < TINY { TINY } else { d };
        c = b + an / c;
        c = if c.abs() < TINY { TINY } else { c };
        let step = d * c;
        h *= step;
        if (step - 1.0).abs() < 4e-16 {
            break;
        }
    }
    let q = (lead * h).clamp(0.0, 1.0);
    (1.0 - q, q)
}

/// The incomplete beta function, from 0 to 1.
fn beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    if x > (a + 1.0) / (a + b + 2.0) {
        return 1.0 - beta_part(b, a, 1.0 - x);
    }
    beta_part(a, b, x)
}

fn beta_part(a: f64, b: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let safe = |v: f64| if v.abs() < TINY { TINY } else { v };
    let lead = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (-x).ln_1p()).exp() / a;
    let (mut c, mut d) = (1.0, 1.0 / safe(1.0 - (a + b) * x / (a + 1.0)));
    let mut h = d;
    for m in 1..100_000 {
        let m = m as f64;
        let e = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        d = 1.0 / safe(1.0 + e * d);
        c = safe(1.0 + e / c);
        h *= d * c;
        let o = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        d = 1.0 / safe(1.0 + o * d);
        c = safe(1.0 + o / c);
        let step = d * c;
        h *= step;
        if (step - 1.0).abs() < 4e-16 {
            break;
        }
    }
    (lead * h).clamp(0.0, 1.0)
}

fn erfc(x: f64) -> f64 {
    let (p, q) = parts(0.5, x * x);
    if x < 0.0 { 1.0 + p } else { q }
}

fn erf(x: f64) -> f64 {
    parts(0.5, x * x).0.copysign(x)
}

/// The share of the normal distribution below `x`.
fn normal(x: f64) -> f64 {
    0.5 * erfc(-x / std::f64::consts::SQRT_2)
}

fn bell(x: f64) -> f64 {
    (-x * x / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// Where `f`, which only rises, is `p`: between `lo` and as far as it takes.
fn inverse(p: f64, lo: f64, hi: f64, f: impl Fn(f64) -> f64) -> Out<f64> {
    if f(lo) >= p {
        return Ok(lo);
    }
    let (mut a, mut b) = (lo, hi);
    for _ in 0..1100 {
        if f(b) >= p {
            break;
        }
        (a, b) = (b, if b <= 0.0 { b / 2.0 + 1.0 } else { b * 2.0 });
        if !b.is_finite() {
            return Err(NUM);
        }
    }
    for _ in 0..2200 {
        let m = a + (b - a) / 2.0;
        if m <= a || m >= b {
            break;
        }
        if f(m) < p { a = m } else { b = m }
    }
    Ok(b)
}

fn normal_inverse(p: f64) -> Out<f64> {
    if !(p > 0.0 && p < 1.0) {
        return Err(NUM);
    }
    if p > 0.5 {
        // `1 - p` is exact there.
        return normal_inverse(1.0 - p).map(|x| -x);
    }
    if p == 0.5 {
        return Ok(0.0);
    }
    inverse(-p, 0.0, 1.0, |x| -normal(-x)).map(|x| -x)
}

/// Above `t`, for `t` from 0.
fn t_tail(t: f64, v: f64) -> f64 {
    0.5 * beta(v / 2.0, 0.5, v / (v + t * t))
}

fn t_below(t: f64, v: f64) -> f64 {
    if t < 0.0 { t_tail(-t, v) } else { 1.0 - t_tail(t, v) }
}

/// Where both tails together are `p`.
fn t_inverse(p: f64, v: f64) -> Out<f64> {
    if !(p > 0.0 && p <= 1.0) || v < 1.0 {
        return Err(NUM);
    }
    inverse(-p, 0.0, 1.0, |t| -2.0 * t_tail(t, v))
}

fn f_below(x: f64, a: f64, b: f64) -> f64 {
    beta(a / 2.0, b / 2.0, a * x / (a * x + b))
}

fn f_above(x: f64, a: f64, b: f64) -> f64 {
    beta(b / 2.0, a / 2.0, b / (a * x + b))
}

fn binomial(k: f64, n: f64, p: f64) -> f64 {
    if k < 0.0 || k > n {
        return 0.0;
    }
    if p == 0.0 || p == 1.0 {
        return f64::from(u8::from(k == if p == 0.0 { 0.0 } else { n }));
    }
    (ln_choose(n, k) + k * p.ln() + (n - k) * (-p).ln_1p()).exp()
}

/// At most `k` of `n`.
fn binomial_to(k: f64, n: f64, p: f64) -> f64 {
    if k < 0.0 {
        0.0
    } else if k >= n {
        1.0
    } else {
        beta(n - k, k + 1.0, 1.0 - p)
    }
}

/* ── of single values ───────────────────────────────────────── */

pub fn of_one(name: &str, v: &[&Value]) -> Out<Value> {
    if let "ERROR.TYPE" | "ERRORTYPE" = name {
        let Value::Error(k) = v[0] else { return Err(ErrorKind::NA) };
        let (excel, office) = match k {
            ErrorKind::Null => (1.0, 521.0),
            ErrorKind::Div0 => (2.0, 532.0),
            ErrorKind::Value => (3.0, 519.0),
            ErrorKind::Ref => (4.0, 524.0),
            ErrorKind::Name => (5.0, 525.0),
            ErrorKind::Num => (6.0, 503.0),
            ErrorKind::NA => (7.0, 32767.0),
            ErrorKind::Circ => (8.0, 522.0),
            ErrorKind::Parse => (3.0, 501.0),
            ErrorKind::Spill => (9.0, 32767.0),
        };
        return Ok(Value::Number(if name == "ERRORTYPE" { office } else { excel }));
    }
    let n = |i: usize| num(v[i]);
    let or = |i: usize, d: f64| v.get(i).map_or(Ok(d), |v| if **v == Value::Empty { Ok(d) } else { num(v) });
    let on = |i: usize, d: bool| v.get(i).map_or(Ok(d), |v| if **v == Value::Empty { Ok(d) } else { truth(v) });
    let s = |i: usize| word(v[i]);
    let int = |i: usize| n(i).map(f64::trunc);
    let text = |s: String| Ok(Value::Text(s));
    let need = |ok: bool| if ok { Ok(()) } else { Err(NUM) };
    let r = match name {
        "ACOSH" => n(0)?.acosh(),
        "ASINH" => {
            let x = n(0)?;
            // Exact for small ones, and the same on both sides.
            (x.abs() + x * x / (1.0 + (x * x + 1.0).sqrt())).ln_1p().copysign(x)
        }
        "ATANH" => n(0)?.atanh(),
        "ACOT" => std::f64::consts::FRAC_PI_2 - n(0)?.atan(),
        "ACOTH" => (1.0 / n(0)?).atanh(),
        "COT" | "COTH" | "CSC" | "CSCH" if n(0)? == 0.0 => return Err(ErrorKind::Div0),
        "COT" => 1.0 / n(0)?.tan(),
        "COTH" => 1.0 / n(0)?.tanh(),
        "CSC" => 1.0 / n(0)?.sin(),
        "CSCH" => 1.0 / n(0)?.sinh(),
        "SEC" => 1.0 / n(0)?.cos(),
        "SECH" => 1.0 / n(0)?.cosh(),
        "SQRTPI" => {
            need(n(0)? >= 0.0)?;
            (n(0)? * std::f64::consts::PI).sqrt()
        }
        "FACTDOUBLE" => {
            let x = int(0)?;
            need((-1.0..=301.0).contains(&x))?;
            let mut p = 1.0;
            let mut i = x;
            while i > 1.0 {
                p *= i;
                i -= 2.0;
            }
            p
        }
        "COMBINA" => {
            let (n, k) = (int(0)?, int(1)?);
            need(n >= 0.0 && k >= 0.0 && !(n == 0.0 && k > 0.0))?;
            if k == 0.0 { 1.0 } else { choose(n + k - 1.0, k) }
        }
        "PERMUTATIONA" => {
            need(int(0)? >= 0.0 && int(1)? >= 0.0)?;
            int(0)?.powf(int(1)?)
        }
        "GAMMA" => gamma(n(0)?)?,
        "GAMMALN" | "GAMMALN.PRECISE" => {
            need(n(0)? > 0.0)?;
            let x = n(0)?;
            if x == 1.0 || x == 2.0 { 0.0 } else { ln_gamma(x) }
        }
        "GAUSS" => 0.5 * erf(n(0)? / std::f64::consts::SQRT_2),
        "PHI" => bell(n(0)?),
        "FISHER" => {
            need(n(0)?.abs() < 1.0)?;
            n(0)?.atanh()
        }
        "FISHERINV" => n(0)?.tanh(),
        "ERF" => {
            let a = erf(n(0)?);
            if v.len() > 1 { erf(n(1)?) - a } else { a }
        }
        "ERF.PRECISE" => erf(n(0)?),
        "ERFC" | "ERFC.PRECISE" => erfc(n(0)?),
        "NORMSDIST" => normal(n(0)?),
        "NORM.S.DIST" => if on(1, true)? { normal(n(0)?) } else { bell(n(0)?) },
        "NORMSINV" | "NORM.S.INV" => normal_inverse(n(0)?)?,
        "NORM.DIST" | "NORMDIST" => {
            let (x, m, d) = (n(0)?, n(1)?, n(2)?);
            need(d > 0.0)?;
            if on(3, true)? { normal((x - m) / d) } else { bell((x - m) / d) / d }
        }
        "NORM.INV" | "NORMINV" => {
            need(n(2)? > 0.0)?;
            n(1)? + n(2)? * normal_inverse(n(0)?)?
        }
        "LOGNORM.DIST" | "LOGNORMDIST" => {
            let (x, m, d) = (n(0)?, or(1, 0.0)?, or(2, 1.0)?);
            need(d > 0.0 && x > 0.0)?;
            let z = (x.ln() - m) / d;
            if on(3, true)? { normal(z) } else { bell(z) / (d * x) }
        }
        "LOGNORM.INV" | "LOGINV" => {
            need(or(2, 1.0)? > 0.0)?;
            (or(1, 0.0)? + or(2, 1.0)? * normal_inverse(n(0)?)?).exp()
        }
        "STANDARDIZE" => {
            need(n(2)? > 0.0)?;
            (n(0)? - n(1)?) / n(2)?
        }
        "CONFIDENCE" | "CONFIDENCE.NORM" | "CONFIDENCE.T" => {
            let (a, d, k) = (n(0)?, n(1)?, int(2)?);
            need(a > 0.0 && a < 1.0 && d > 0.0 && k >= 1.0)?;
            if name == "CONFIDENCE.T" {
                if k == 1.0 {
                    return Err(ErrorKind::Div0);
                }
                t_inverse(a, k - 1.0)? * d / k.sqrt()
            } else {
                -normal_inverse(a / 2.0)? * d / k.sqrt()
            }
        }
        "T.DIST" => {
            let (x, f) = (n(0)?, int(1)?);
            need(f >= 1.0)?;
            if on(2, true)? { t_below(x, f) } else { (ln_gamma((f + 1.0) / 2.0) - ln_gamma(f / 2.0) - (f + 1.0) / 2.0 * (x * x / f).ln_1p()).exp() / (f * std::f64::consts::PI).sqrt() }
        }
        "T.DIST.RT" => {
            need(int(1)? >= 1.0)?;
            if n(0)? < 0.0 { 1.0 - t_tail(-n(0)?, int(1)?) } else { t_tail(n(0)?, int(1)?) }
        }
        "T.DIST.2T" | "TDIST" => {
            let tails = if name == "TDIST" { int(2)? } else { 2.0 };
            need(n(0)? >= 0.0 && int(1)? >= 1.0 && (tails == 1.0 || tails == 2.0))?;
            tails * t_tail(n(0)?, int(1)?)
        }
        "T.INV" => {
            let p = n(0)?;
            need(p > 0.0 && p < 1.0)?;
            if p < 0.5 { -t_inverse(2.0 * p, int(1)?)? } else { t_inverse(2.0 * (1.0 - p), int(1)?)? }
        }
        "T.INV.2T" | "TINV" => t_inverse(n(0)?, int(1)?)?,
        "CHISQ.DIST" | "CHISQDIST" => {
            let (x, k) = (n(0)?, int(1)?);
            need(k >= 1.0 && (x >= 0.0 || name == "CHISQDIST"))?;
            if x < 0.0 {
                0.0
            } else if on(2, true)? {
                parts(k / 2.0, x / 2.0).0
            } else {
                gamma_height(x, k / 2.0, 2.0)
            }
        }
        "CHISQ.DIST.RT" | "CHIDIST" => {
            need(n(0)? >= 0.0 && int(1)? >= 1.0)?;
            parts(int(1)? / 2.0, n(0)? / 2.0).1
        }
        "CHISQ.INV" | "CHISQINV" => {
            let (p, k) = (n(0)?, int(1)?);
            need((0.0..1.0).contains(&p) && k >= 1.0)?;
            if p == 0.0 { 0.0 } else { inverse(p, 0.0, k, |x| parts(k / 2.0, x / 2.0).0)? }
        }
        "CHISQ.INV.RT" | "CHIINV" => {
            let (p, k) = (n(0)?, int(1)?);
            need(p > 0.0 && p <= 1.0 && k >= 1.0)?;
            if p == 1.0 { 0.0 } else { inverse(-p, 0.0, k, |x| -parts(k / 2.0, x / 2.0).1)? }
        }
        "F.DIST" => {
            let (x, a, b) = (n(0)?, int(1)?, int(2)?);
            need(x >= 0.0 && a >= 1.0 && b >= 1.0)?;
            if on(3, true)? {
                f_below(x, a, b)
            } else if x == 0.0 {
                if a < 2.0 { f64::INFINITY } else if a == 2.0 { 1.0 } else { 0.0 }
            } else {
                (ln_gamma((a + b) / 2.0) - ln_gamma(a / 2.0) - ln_gamma(b / 2.0) + a / 2.0 * (a / b).ln() + (a / 2.0 - 1.0) * x.ln() - (a + b) / 2.0 * (a * x / b).ln_1p()).exp()
            }
        }
        "F.DIST.RT" | "FDIST" => {
            need(n(0)? >= 0.0 && int(1)? >= 1.0 && int(2)? >= 1.0)?;
            f_above(n(0)?, int(1)?, int(2)?)
        }
        "F.INV" => {
            let (p, a, b) = (n(0)?, int(1)?, int(2)?);
            need((0.0..1.0).contains(&p) && a >= 1.0 && b >= 1.0)?;
            if p == 0.0 { 0.0 } else { inverse(p, 0.0, 1.0, |x| f_below(x, a, b))? }
        }
        "F.INV.RT" | "FINV" => {
            let (p, a, b) = (n(0)?, int(1)?, int(2)?);
            need(p > 0.0 && p <= 1.0 && a >= 1.0 && b >= 1.0)?;
            if p == 1.0 { 0.0 } else { inverse(-p, 0.0, 1.0, |x| -f_above(x, a, b))? }
        }
        "GAMMA.DIST" | "GAMMADIST" => {
            let (x, a, b) = (n(0)?, n(1)?, n(2)?);
            need(x >= 0.0 && a > 0.0 && b > 0.0)?;
            if on(3, true)? { parts(a, x / b).0 } else { gamma_height(x, a, b) }
        }
        "GAMMA.INV" | "GAMMAINV" => {
            let (p, a, b) = (n(0)?, n(1)?, n(2)?);
            need((0.0..1.0).contains(&p) && a > 0.0 && b > 0.0)?;
            if p == 0.0 { 0.0 } else { inverse(p, 0.0, a, |x| parts(a, x).0)? * b }
        }
        "BETA.DIST" | "BETADIST" => {
            // The newer one asks for the kind before the ends, LibreOffice's old one after them.
            let new = name == "BETA.DIST";
            let (x, a, b) = (n(0)?, n(1)?, n(2)?);
            let (lo, hi) = (or(if new { 4 } else { 3 }, 0.0)?, or(if new { 5 } else { 4 }, 1.0)?);
            let whole = on(if new { 3 } else { 5 }, true)?;
            need(a > 0.0 && b > 0.0 && lo < hi)?;
            need((lo..=hi).contains(&x))?;
            let z = (x - lo) / (hi - lo);
            if whole { beta(a, b, z) } else { ((a - 1.0) * z.ln() + (b - 1.0) * (-z).ln_1p() + ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b)).exp() / (hi - lo) }
        }
        "BETA.INV" | "BETAINV" => {
            let (p, a, b, lo, hi) = (n(0)?, n(1)?, n(2)?, or(3, 0.0)?, or(4, 1.0)?);
            need(p > 0.0 && p < 1.0 && a > 0.0 && b > 0.0 && lo < hi)?;
            lo + (hi - lo) * inverse(p, 0.0, 1.0, |x| beta(a, b, x))?
        }
        "BINOM.DIST" | "BINOMDIST" => {
            let (k, t, p) = (int(0)?, int(1)?, n(2)?);
            need(k >= 0.0 && k <= t && (0.0..=1.0).contains(&p))?;
            if on(3, true)? { binomial_to(k, t, p) } else { binomial(k, t, p) }
        }
        "BINOM.DIST.RANGE" | "B" => {
            let (t, p, a) = (int(0)?, n(1)?, int(2)?);
            let b = or(3, a)?.trunc();
            need(t >= 0.0 && (0.0..=1.0).contains(&p) && a >= 0.0 && a <= b && b <= t)?;
            if b - a < 1000.0 { (a as u64..=b as u64).map(|k| binomial(k as f64, t, p)).sum() } else { binomial_to(b, t, p) - binomial_to(a - 1.0, t, p) }
        }
        "BINOM.INV" | "CRITBINOM" => {
            let (t, p, a) = (int(0)?, n(1)?, n(2)?);
            need(t >= 0.0 && (0.0..=1.0).contains(&p) && a > 0.0 && a < 1.0)?;
            let (mut lo, mut hi) = (0u64, t as u64);
            while lo < hi {
                let m = lo + (hi - lo) / 2;
                if binomial_to(m as f64, t, p) >= a { hi = m } else { lo = m + 1 }
            }
            lo as f64
        }
        "NEGBINOM.DIST" | "NEGBINOMDIST" => {
            let (f, s, p) = (int(0)?, int(1)?, n(2)?);
            need(f >= 0.0 && s >= 1.0 && p > 0.0 && p <= 1.0)?;
            if name == "NEGBINOM.DIST" && on(3, true)? { beta(s, f + 1.0, p) } else if p == 1.0 { f64::from(u8::from(f == 0.0)) } else { (ln_choose(f + s - 1.0, f) + s * p.ln() + f * (-p).ln_1p()).exp() }
        }
        "HYPGEOM.DIST" | "HYPGEOMDIST" => {
            let (x, k, m, t) = (int(0)?, int(1)?, int(2)?, int(3)?);
            need(x >= 0.0 && x <= k && x <= m && k <= t && m <= t && x >= k + m - t)?;
            let one = |x: f64| if x < 0.0 || x < k + m - t { 0.0 } else { (ln_choose(m, x) + ln_choose(t - m, k - x) - ln_choose(t, k)).exp() };
            if on(4, false)? { (0..=x as u64).map(|i| one(i as f64)).sum::<f64>().min(1.0) } else { one(x) }
        }
        "POISSON" | "POISSON.DIST" => {
            let (x, m) = (int(0)?, n(1)?);
            need(x >= 0.0 && m >= 0.0)?;
            if m == 0.0 {
                f64::from(u8::from(on(2, true)? || x == 0.0))
            } else if on(2, true)? {
                parts(x + 1.0, m).1
            } else {
                (x * m.ln() - m - ln_gamma(x + 1.0)).exp()
            }
        }
        "EXPON.DIST" | "EXPONDIST" => {
            let (x, l) = (n(0)?, n(1)?);
            need(x >= 0.0 && l > 0.0)?;
            if on(2, true)? { -(-l * x).exp_m1() } else { l * (-l * x).exp() }
        }
        "WEIBULL" | "WEIBULL.DIST" => {
            let (x, a, b) = (n(0)?, n(1)?, n(2)?);
            need(x >= 0.0 && a > 0.0 && b > 0.0)?;
            let z = (x / b).powf(a);
            if on(3, true)? { -(-z).exp_m1() } else { a / b * (x / b).powf(a - 1.0) * (-z).exp() }
        }
        "BITAND" | "BITOR" | "BITXOR" | "BITLSHIFT" | "BITRSHIFT" => {
            const MOST: f64 = 281_474_976_710_655.0;
            let (a, b) = (n(0)?, n(1)?);
            need((0.0..=MOST).contains(&a) && a.fract() == 0.0)?;
            if name.ends_with("SHIFT") {
                need(b.abs() <= 53.0)?;
                let b = if name == "BITLSHIFT" { b.trunc() } else { -b.trunc() };
                let r = (a * 2f64.powf(b)).floor();
                need(r <= MOST)?;
                r
            } else {
                need((0.0..=MOST).contains(&b) && b.fract() == 0.0)?;
                let (a, b) = (a as u64, b as u64);
                (match name { "BITAND" => a & b, "BITOR" => a | b, _ => a ^ b }) as f64
            }
        }
        "CEILING.PRECISE" | "ISO.CEILING" | "FLOOR.PRECISE" => {
            let (x, step) = (n(0)?, or(1, 1.0)?.abs());
            if step == 0.0 {
                0.0
            } else {
                let q = crate::engine::clean(x / step);
                (if name == "FLOOR.PRECISE" { q.floor() } else { q.ceil() }) * step
            }
        }
        "DELTA" => f64::from(u8::from(n(0)? == or(1, 0.0)?)),
        "GESTEP" => f64::from(u8::from(n(0)? >= or(1, 0.0)?)),
        "EFFECT" => {
            need(n(0)? > 0.0 && int(1)? >= 1.0)?;
            (int(1)? * (n(0)? / int(1)?).ln_1p()).exp_m1()
        }
        "NOMINAL" => {
            need(n(0)? > 0.0 && int(1)? >= 1.0)?;
            (n(0)?.ln_1p() / int(1)?).exp_m1() * int(1)?
        }
        "DOLLARDE" | "DOLLARFR" => {
            let (x, d) = (n(0)?, int(1)?);
            need(d >= 0.0)?;
            if d < 1.0 {
                return Err(ErrorKind::Div0);
            }
            let k = 10f64.powf(d.log10().ceil()) / d;
            x.trunc() + if name == "DOLLARDE" { x.fract() * k } else { x.fract() / k }
        }
        "DOLLAR" => {
            let d = or(1, 2.0)?.trunc();
            let x = crate::functions::round(n(0)?, d, "ROUND");
            let zeros = "0".repeat(d.clamp(0.0, 30.0) as usize);
            let body = format!("$#,##0{}{zeros}", if zeros.is_empty() { "" } else { "." });
            return text(numfmt::format_with_code(x, &format!("{body};({body})")));
        }
        "ROMAN" => {
            let kind = match v.get(1) {
                Some(Value::Bool(b)) => if *b { 0.0 } else { 4.0 },
                _ => or(1, 0.0)?.trunc(),
            };
            let x = int(0)?;
            if !(0.0..=3999.0).contains(&x) || !(0.0..=4.0).contains(&kind) {
                return Err(VALUE);
            }
            return text(roman(x as u32, kind as u32));
        }
        "ARABIC" => arabic(&s(0)?).ok_or(VALUE)?,
        "BASE" => {
            let (x, b, w) = (int(0)?, int(1)?, or(2, 0.0)?);
            need((0.0..9.007_199_254_740_992e15).contains(&x) && (2.0..=36.0).contains(&b) && (0.0..=255.0).contains(&w))?;
            return text(based(x as u64, b as u64, w as usize));
        }
        "DECIMAL" => {
            let (t, b) = (s(0)?, int(1)?);
            need((2.0..=36.0).contains(&b))?;
            let t = t.trim().to_lowercase();
            let t = if b == 16.0 { t.trim_start_matches("0x").trim_start_matches('x').trim_end_matches('h') } else { &t };
            let mut r = 0.0;
            for c in t.chars() {
                r = r * b + f64::from(c.to_digit(b as u32).ok_or(NUM)?);
            }
            r
        }
        "BIN2DEC" => signed(&s(0)?, 2)?,
        "OCT2DEC" => signed(&s(0)?, 8)?,
        "HEX2DEC" => signed(&s(0)?, 16)?,
        "BIN2HEX" | "BIN2OCT" | "DEC2BIN" | "DEC2HEX" | "DEC2OCT" | "HEX2BIN" | "HEX2OCT" | "OCT2BIN" | "OCT2HEX" => {
            let x = match &name[..3] { "BIN" => signed(&s(0)?, 2)?, "HEX" => signed(&s(0)?, 16)?, "OCT" => signed(&s(0)?, 8)?, _ => int(0)? };
            let (to, half) = match &name[4..] { "BIN" => (2, 512.0), "OCT" => (8, 536_870_912.0), _ => (16, 549_755_813_888.0) };
            need(x >= -half && x < half)?;
            if x < 0.0 {
                return text(based((2.0 * half + x) as u64, to, 10));
            }
            let t = based(x as u64, to, 0);
            if v.len() > 1 {
                need(int(1)? >= t.len() as f64 && int(1)? <= 10.0)?;
                let w = int(1)? as usize;
                return text(format!("{t:0>w$}"));
            }
            return text(t);
        }
        "NUMBERVALUE" => {
            let sign = |i: usize, d: char| v.get(i).filter(|v| ***v != Value::Empty).map_or(Ok(d), |v| word(v)?.chars().next().ok_or(VALUE));
            let (point, group) = (sign(1, '.')?, sign(2, ',')?);
            if let Value::Number(n) = v[0] {
                return finite(*n);
            }
            let t: String = s(0)?.chars().filter(|c| !c.is_whitespace()).collect();
            if t.is_empty() {
                return finite(0.0);
            }
            let (whole, rest) = t.split_once(point).map_or((t.as_str(), None), |(a, b)| (a, Some(b)));
            let digits = whole.replace(group, "") + &rest.map_or(String::new(), |r| format!(".{r}"));
            let percents = digits.len() - digits.trim_end_matches('%').len();
            digits.trim_end_matches('%').parse::<f64>().ok().filter(|n| n.is_finite()).ok_or(VALUE)? / 100f64.powi(percents as i32)
        }
        "CONVERT" => convert(n(0)?, &s(1)?, &s(2)?)?,
        "EUROCONVERT" => {
            let (a, b) = (euro(&s(1)?).ok_or(VALUE)?, euro(&s(2)?).ok_or(VALUE)?);
            let x = n(0)?;
            if a.0 == b.0 {
                x
            } else {
                let mut mid = x / a.0;
                if v.len() > 4 && a.0 != 1.0 && b.0 != 1.0 {
                    mid = crate::functions::round(mid, n(4)?, "ROUND");
                }
                let r = mid * b.0;
                if on(3, false)? { r } else { crate::functions::round(r, b.1, "ROUND") }
            }
        }
        "ROT13" => {
            return text(s(0)?.chars().map(|c| match c {
                'a'..='z' => ((c as u8 - b'a' + 13) % 26 + b'a') as char,
                'A'..='Z' => ((c as u8 - b'A' + 13) % 26 + b'A') as char,
                c => c,
            }).collect());
        }
        // As with a language of single bytes, and Asian letters as two.
        "LENB" => s(0)?.chars().map(width).sum::<usize>() as f64,
        "LEFTB" | "RIGHTB" | "MIDB" => {
            let t: Vec<char> = s(0)?.chars().collect();
            let count = if name == "MIDB" { n(2)? } else { or(1, 1.0)? }.trunc();
            let from = if name == "MIDB" { int(1)? } else { 1.0 };
            if count < 0.0 || from < 1.0 {
                return Err(VALUE);
            }
            let all: usize = t.iter().map(|c| width(*c)).sum();
            let from = if name == "RIGHTB" { all.saturating_sub(count as usize) } else { from as usize - 1 };
            let to = from.saturating_add(count as usize);
            let mut at = 0;
            let mut out = String::new();
            for c in t {
                let end = at + width(c);
                if at >= from && end <= to {
                    out.push(c);
                } else if at < to && end > from {
                    // Half a letter is a space.
                    out.push(' ');
                }
                at = end;
            }
            return text(out);
        }
        "ASC" => return text(s(0)?.chars().map(|c| match c { '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c), '\u{3000}' => ' ', c => c }).collect()),
        "JIS" | "DBCS" => return text(s(0)?.chars().map(|c| match c { '!'..='~' => char::from_u32(c as u32 + 0xfee0).unwrap_or(c), ' ' => '\u{3000}', c => c }).collect()),
        "ENCODEURL" => {
            return text(s(0)?.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect());
        }
        "ISLEAPYEAR" | "DAYSINMONTH" | "DAYSINYEAR" | "WEEKSINYEAR" => {
            let (y, m, _) = numfmt::ymd_from_serial(day(v[0])?);
            let first = |y: i64| numfmt::serial_from_ymd(y, 1, 1);
            match name {
                "ISLEAPYEAR" => f64::from(u8::from(first(y + 1) - first(y) == 366.0)),
                "DAYSINMONTH" => numfmt::serial_from_ymd(y, i64::from(m) + 1, 1) - numfmt::serial_from_ymd(y, i64::from(m), 1),
                "DAYSINYEAR" => first(y + 1) - first(y),
                // 53 when it begins or ends on a Thursday.
                _ => if from_monday(first(y)) == 3 || from_monday(first(y + 1) - 1.0) == 3 { 53.0 } else { 52.0 },
            }
        }
        "WEEKS" | "MONTHS" | "YEARS" => {
            let (a, b, kind) = (day(v[0])?, day(v[1])?, int(2)?);
            let ((y1, m1, d1), (y2, m2, d2)) = (numfmt::ymd_from_serial(a), numfmt::ymd_from_serial(b));
            let months = (y2 - y1) * 12 + i64::from(m2) - i64::from(m1);
            // Whole ones, or those of the calendar between them.
            let whole = months - if b >= a { i64::from(d2 < d1) } else { -i64::from(d2 > d1) };
            match (name, kind == 0.0) {
                ("WEEKS", true) => ((b - a) / 7.0).trunc(),
                ("WEEKS", false) => ((b - from_monday(b) as f64) - (a - from_monday(a) as f64)) / 7.0,
                ("MONTHS", true) => whole as f64,
                ("MONTHS", false) => months as f64,
                (_, true) => (whole / 12) as f64,
                _ => (y2 - y1) as f64,
            }
        }
        "EASTERSUNDAY" => {
            let y = int(0)?;
            let y = if y < 100.0 { y + if y < 30.0 { 2000.0 } else { 1900.0 } } else { y } as i64;
            need((1583..=9956).contains(&y))?;
            let (n, b, c) = (y % 19, y / 100, y % 100);
            let (d, e) = (b / 4, b % 4);
            let g = (b - (b + 8) / 25 + 1) / 3;
            let h = (19 * n + b - d - g + 15) % 30;
            let l = (32 + 2 * e + 2 * (c / 4) - h - c % 4) % 7;
            let m = (n + 11 * h + 22 * l) / 451;
            let o = h + l - 7 * m + 114;
            numfmt::serial_from_ymd(y, o / 31, o % 31 + 1)
        }
        "RRI" => {
            need(n(0)? > 0.0 && n(1)? != 0.0)?;
            (n(2)? / n(1)?).powf(1.0 / n(0)?) - 1.0
        }
        "PDURATION" => {
            need(n(0)? > 0.0 && n(1)? > 0.0 && n(2)? > 0.0)?;
            ((n(2)?).ln() - (n(1)?).ln()) / n(0)?.ln_1p()
        }
        "ISPMT" => n(3)? * n(0)? * (n(1)? / n(2)? - 1.0),
        "SYD" => {
            let (cost, rest, life, at) = (n(0)?, n(1)?, n(2)?, n(3)?);
            need(life > 0.0 && at >= 1.0 && at <= life)?;
            (cost - rest) * (life - at + 1.0) * 2.0 / (life * (life + 1.0))
        }
        "DB" => {
            let (cost, rest, life, at, first) = (n(0)?, n(1)?, int(2)?, int(3)?, or(4, 12.0)?.trunc());
            need(cost >= 0.0 && rest >= 0.0 && life > 0.0 && at >= 1.0 && at <= life + 1.0 && (1.0..=12.0).contains(&first) && !(at == life + 1.0 && first == 12.0))?;
            if cost == 0.0 {
                return finite(0.0);
            }
            let rate = crate::functions::round(1.0 - (rest / cost).powf(1.0 / life), 3.0, "ROUND");
            let mut gone = cost * rate * first / 12.0;
            let mut now = gone;
            for i in 2..=at as u64 {
                now = (cost - gone) * rate * if i as f64 == life + 1.0 { (12.0 - first) / 12.0 } else { 1.0 };
                gone += now;
            }
            now
        }
        "DDB" => {
            let (cost, rest, life, at, k) = (n(0)?, n(1)?, n(2)?, n(3)?, or(4, 2.0)?);
            need(cost >= 0.0 && rest >= 0.0 && life > 0.0 && at >= 1.0 && at <= life && k > 0.0)?;
            falling(cost, rest, life, at, k)
        }
        "VDB" => {
            let (cost, rest, life, from, to, k, plain) = (n(0)?, n(1)?, n(2)?, n(3)?, n(4)?, or(5, 2.0)?, on(6, false)?);
            need(cost >= 0.0 && rest >= 0.0 && life > 0.0 && from >= 0.0 && to >= from && to <= life && k > 0.0)?;
            let (mut sum, mut left) = (0.0, cost);
            for i in 0..life.ceil() as u64 {
                let i = i as f64;
                // Evenly over the rest once that is more.
                let even = (left - rest).max(0.0) / (life - i);
                let mut one = (left * (k / life).min(1.0)).min((left - rest).max(0.0));
                if !plain && even > one {
                    one = even;
                }
                left -= one;
                sum += one * ((to.min(i + 1.0) - from.max(i)).max(0.0));
            }
            sum
        }
        "CUMIPMT" | "CUMPRINC" => {
            let (rate, count, now, from, to, first) = (n(0)?, n(1)?, n(2)?, int(3)?, int(4)?, int(5)?);
            need(rate > 0.0 && count > 0.0 && now > 0.0 && from >= 1.0 && to >= from && to <= count && (first == 0.0 || first == 1.0))?;
            let g = (1.0 + rate).powf(count);
            let pay = -now * g * rate / ((1.0 + rate * first) * (g - 1.0));
            let mut interest = 0.0;
            for i in from as u64..=to as u64 {
                let i = i as f64;
                let k = i - 1.0;
                let g = (1.0 + rate).powf(k);
                let left = now * g + pay * (1.0 + rate * first) * (g - 1.0) / rate;
                interest += if first == 1.0 { if i == 1.0 { 0.0 } else { -left * rate / (1.0 + rate) } } else { -left * rate };
            }
            if name == "CUMIPMT" { interest } else { pay * (to - from + 1.0) - interest }
        }
        "DISC" | "INTRATE" | "RECEIVED" => {
            let share = crate::functions::yearfrac(day(v[0])?, day(v[1])?, or(4, 0.0)?.trunc() as i64)?;
            need(day(v[0])? < day(v[1])? && n(2)? > 0.0 && n(3)? > 0.0)?;
            match name {
                "DISC" => (1.0 - n(2)? / n(3)?) / share,
                "INTRATE" => (n(3)? / n(2)? - 1.0) / share,
                _ => n(2)? / (1.0 - n(3)? * share),
            }
        }
        "TBILLEQ" | "TBILLPRICE" | "TBILLYIELD" => {
            let days = day(v[1])?.floor() - day(v[0])?.floor();
            need(days > 0.0 && days <= 366.0 && n(2)? > 0.0)?;
            match name {
                "TBILLPRICE" => 100.0 * (1.0 - n(2)? * days / 360.0),
                "TBILLYIELD" => (100.0 - n(2)?) / n(2)? * 360.0 / days,
                _ => 365.0 * n(2)? / (360.0 - n(2)? * days),
            }
        }
        _ => return Err(ErrorKind::Name),
    };
    finite(r)
}

fn choose(n: f64, k: f64) -> f64 {
    let k = k.min(n - k);
    if k > 1000.0 {
        return ln_choose(n, k).exp();
    }
    (0..k as u64).fold(1.0, |a, i| a * (n - i as f64) / (i as f64 + 1.0)).round()
}

fn gamma_height(x: f64, a: f64, b: f64) -> f64 {
    if x == 0.0 {
        return if a < 1.0 { f64::INFINITY } else if a == 1.0 { 1.0 / b } else { 0.0 };
    }
    ((a - 1.0) * (x / b).ln() - x / b - ln_gamma(a)).exp() / b
}

/// The loss of value of one year, always a share of what is left.
fn falling(cost: f64, rest: f64, life: f64, at: f64, k: f64) -> f64 {
    let rate = (k / life).min(1.0);
    let old = if rate >= 1.0 { if at == 1.0 { cost } else { 0.0 } } else { cost * (1.0 - rate).powf(at - 1.0) };
    let new = cost * (1.0 - rate).powf(at);
    (old - new.max(rest)).max(0.0)
}

fn day(v: &Value) -> Out<f64> {
    match v {
        Value::Text(s) => numfmt::parse_date_text(s).map_or_else(|| num(v), Ok),
        v => num(v),
    }
}

/// 0 = Monday to 6 = Sunday.
fn from_monday(s: f64) -> i64 {
    (s.floor() as i64 + 5).rem_euclid(7)
}

fn width(c: char) -> usize {
    if matches!(c as u32, 0x1100..=0x115f | 0x2e80..=0x9fff | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x20000..=0x3fffd) { 2 } else { 1 }
}

fn based(mut x: u64, b: u64, wide: usize) -> String {
    let mut out = Vec::new();
    while x > 0 || out.is_empty() {
        out.push(char::from_digit((x % b) as u32, b as u32).unwrap_or('0').to_ascii_uppercase());
        x /= b;
    }
    while out.len() < wide {
        out.push('0');
    }
    out.iter().rev().collect()
}

/// Ten digits whose first bit is the sign.
fn signed(t: &str, b: u32) -> Out<f64> {
    let t = t.trim();
    if t.len() > 10 {
        return Err(NUM);
    }
    let n = if t.is_empty() { 0 } else { u64::from_str_radix(t, b).map_err(|_| NUM)? };
    let all = u64::from(b).pow(10);
    Ok(if t.len() == 10 && n >= all / 2 { n as f64 - all as f64 } else { n as f64 })
}

fn roman(mut x: u32, mode: u32) -> String {
    const SIGN: [char; 7] = ['M', 'D', 'C', 'L', 'X', 'V', 'I'];
    const WORTH: [u32; 7] = [1000, 500, 100, 50, 10, 5, 1];
    let mut out = String::new();
    for i in 0..4 {
        let mut at = 2 * i;
        let digit = x / WORTH[at];
        if digit % 5 == 4 {
            let big = if digit == 4 { at - 1 } else { at - 2 };
            let mut step = 0;
            // Shorter ways take a smaller sign off a bigger one.
            while step < mode && at < 6 {
                step += 1;
                if WORTH[big] - WORTH[at + 1] <= x { at += 1 } else { step = mode }
            }
            out.push(SIGN[at]);
            out.push(SIGN[big]);
            x = x + WORTH[at] - WORTH[big];
        } else {
            if digit > 4 {
                out.push(SIGN[at - 1]);
            }
            (0..digit % 5).for_each(|_| out.push(SIGN[at]));
            x %= WORTH[at];
        }
    }
    out
}

fn arabic(t: &str) -> Option<f64> {
    let t = t.trim().to_uppercase();
    let (sign, t) = t.strip_prefix('-').map_or((1.0, t.as_str()), |t| (-1.0, t));
    let v: Vec<f64> = t.chars().map(|c| Some(match c { 'I' => 1.0, 'V' => 5.0, 'X' => 10.0, 'L' => 50.0, 'C' => 100.0, 'D' => 500.0, 'M' => 1000.0, _ => return None })).collect::<Option<_>>()?;
    Some(sign * v.iter().enumerate().map(|(i, x)| if v.get(i + 1).is_some_and(|n| n > x) { -x } else { *x }).sum::<f64>())
}

/// How many of a currency a euro was, and its digits after the point.
fn euro(code: &str) -> Option<(f64, f64)> {
    Some(match code.trim().to_uppercase().as_str() {
        "EUR" => (1.0, 2.0),
        "ATS" => (13.7603, 2.0),
        "BEF" | "LUF" => (40.3399, 0.0),
        "DEM" => (1.95583, 2.0),
        "ESP" => (166.386, 0.0),
        "FIM" => (5.94573, 2.0),
        "FRF" => (6.55957, 2.0),
        "IEP" => (0.787564, 2.0),
        "ITL" => (1936.27, 0.0),
        "NLG" => (2.20371, 2.0),
        "PTE" => (200.482, 0.0),
        "GRD" => (340.75, 0.0),
        "SIT" => (239.64, 2.0),
        "MTL" => (0.4293, 2.0),
        "CYP" => (0.585274, 2.0),
        "SKK" => (30.126, 2.0),
        "EEK" => (15.6466, 2.0),
        "LVL" => (0.702804, 2.0),
        "LTL" => (3.4528, 2.0),
        "HRK" => (7.5345, 2.0),
        _ => return None,
    })
}

/// Units by kind: name, how many of the first of the kind it is, whether it takes prefixes.
const UNITS: &[&[(&str, f64, bool)]] = &[
    &[("g", 1.0, true), ("sg", 14593.9029372064, false), ("lbm", 453.59237, false), ("u", 1.660538782e-24, true), ("ozm", 28.349523125, false), ("grain", 0.06479891, false), ("cwt", 45359.237, false), ("shweight", 45359.237, false),
        ("uk_cwt", 50802.34544, false), ("lcwt", 50802.34544, false), ("hweight", 50802.34544, false), ("stone", 6350.29318, false), ("ton", 907184.74, false), ("uk_ton", 1016046.9088, false), ("LTON", 1016046.9088, false), ("brton", 1016046.9088, false)],
    &[("m", 1.0, true), ("mi", 1609.344, false), ("Nmi", 1852.0, false), ("in", 0.0254, false), ("ft", 0.3048, false), ("yd", 0.9144, false), ("ang", 1e-10, true), ("ell", 1.143, false), ("ly", 9.46073047258080e15, true),
        ("parsec", 3.085677581491367e16, true), ("pc", 3.085677581491367e16, true), ("Picapt", 0.0254 / 72.0, false), ("Pica", 0.0254 / 72.0, false), ("picapt", 0.0254 / 72.0, false), ("pica", 0.0254 / 6.0, false), ("survey_mi", 1609.3472186944373, false)],
    &[("sec", 1.0, true), ("s", 1.0, true), ("mn", 60.0, false), ("min", 60.0, false), ("hr", 3600.0, false), ("day", 86400.0, false), ("d", 86400.0, false), ("yr", 31557600.0, false)],
    &[("Pa", 1.0, true), ("p", 1.0, true), ("atm", 101325.0, true), ("at", 101325.0, true), ("mmHg", 133.322, true), ("Torr", 101325.0 / 760.0, false), ("psi", 6894.757293168361, false)],
    &[("N", 1.0, true), ("dyn", 1e-5, true), ("dy", 1e-5, true), ("lbf", 4.4482216152605, false), ("pond", 0.00980665, true)],
    &[("J", 1.0, true), ("e", 1e-7, true), ("c", 4.184, true), ("cal", 4.1868, true), ("eV", 1.602176487e-19, true), ("ev", 1.602176487e-19, true), ("HPh", 2684519.537696173, false), ("hh", 2684519.537696173, false), ("Wh", 3600.0, true),
        ("wh", 3600.0, true), ("flb", 1.3558179483314, false), ("BTU", 1055.05585262, false), ("btu", 1055.05585262, false)],
    &[("W", 1.0, true), ("w", 1.0, true), ("HP", 745.6998715822702, false), ("h", 745.6998715822702, false), ("PS", 735.49875, false)],
    &[("T", 1.0, true), ("ga", 1e-4, true)],
    &[("l", 1.0, true), ("L", 1.0, true), ("lt", 1.0, true), ("tsp", 0.00492892159375, false), ("tspm", 0.005, false), ("tbs", 0.01478676478125, false), ("oz", 0.0295735295625, false), ("cup", 0.2365882365, false), ("pt", 0.473176473, false),
        ("us_pt", 0.473176473, false), ("uk_pt", 0.56826125, false), ("qt", 0.946352946, false), ("uk_qt", 1.1365225, false), ("gal", 3.785411784, false), ("uk_gal", 4.54609, false), ("m3", 1000.0, true), ("m^3", 1000.0, true),
        ("ft3", 28.316846592, false), ("ft^3", 28.316846592, false), ("in3", 0.016387064, false), ("in^3", 0.016387064, false), ("yd3", 764.554857984, false), ("yd^3", 764.554857984, false), ("mi3", 4168181825440.579584, false), ("mi^3", 4168181825440.579584, false),
        ("Nmi3", 6352182208000.0, false), ("Nmi^3", 6352182208000.0, false), ("ang3", 1e-27, true), ("ang^3", 1e-27, true), ("barrel", 158.987294928, false), ("bushel", 35.23907016688, false), ("regton", 2831.6846592, false), ("GRT", 2831.6846592, false),
        ("MTON", 1132.67386368, false)],
    &[("m2", 1.0, true), ("m^2", 1.0, true), ("ha", 10000.0, false), ("ar", 100.0, true), ("us_acre", 4046.8726098742523, false), ("uk_acre", 4046.8564224, false), ("ft2", 0.09290304, false), ("ft^2", 0.09290304, false), ("in2", 0.00064516, false),
        ("in^2", 0.00064516, false), ("yd2", 0.83612736, false), ("yd^2", 0.83612736, false), ("mi2", 2589988.110336, false), ("mi^2", 2589988.110336, false), ("Nmi2", 3429904.0, false), ("Nmi^2", 3429904.0, false), ("ang2", 1e-20, true),
        ("ang^2", 1e-20, true), ("Morgen", 2500.0, false)],
    &[("m/s", 1.0, true), ("m/sec", 1.0, true), ("m/h", 1.0 / 3600.0, true), ("m/hr", 1.0 / 3600.0, true), ("mph", 0.44704, false), ("kn", 1852.0 / 3600.0, false), ("admkn", 0.514773333333333, false)],
    &[("bit", 1.0, true), ("byte", 8.0, true)],
];

const PREFIXES: [(&str, f64); 21] = [
    ("da", 1e1), ("e", 1e1), ("Y", 1e24), ("Z", 1e21), ("E", 1e18), ("P", 1e15), ("T", 1e12), ("G", 1e9), ("M", 1e6), ("k", 1e3), ("h", 1e2), ("d", 1e-1), ("c", 1e-2), ("m", 1e-3), ("u", 1e-6), ("n", 1e-9), ("p", 1e-12), ("f", 1e-15),
    ("a", 1e-18), ("z", 1e-21), ("y", 1e-24),
];

/// The kind of a unit and how many of the first of it.
fn unit(name: &str) -> Option<(usize, f64)> {
    let find = |n: &str| UNITS.iter().enumerate().find_map(|(k, l)| l.iter().find(|u| u.0 == n).map(|u| (k, u)));
    if let Some((k, u)) = find(name) {
        return Some((k, u.1));
    }
    for (p, x) in [("Yi", 80), ("Zi", 70), ("Ei", 60), ("Pi", 50), ("Ti", 40), ("Gi", 30), ("Mi", 20), ("ki", 10)] {
        if let Some((k, u)) = name.strip_prefix(p).and_then(find).filter(|u| u.0 == UNITS.len() - 1) {
            return Some((k, u.1 * 2f64.powi(x)));
        }
    }
    PREFIXES.iter().find_map(|(p, x)| {
        let rest = name.strip_prefix(*p)?;
        let (k, u) = find(rest).filter(|u| u.1 .2)?;
        let power = if rest.ends_with('2') { 2 } else if rest.ends_with('3') { 3 } else { 1 };
        Some((k, u.1 * x.powi(power)))
    })
}

fn convert(x: f64, from: &str, to: &str) -> Out<f64> {
    // Temperatures: to kelvins and back.
    let warm = |u: &str| Some(match u { "C" | "cel" => (1.0, 273.15), "F" | "fah" => (5.0 / 9.0, 459.67 * 5.0 / 9.0), "K" | "kel" => (1.0, 0.0), "Rank" => (5.0 / 9.0, 0.0), "Reau" => (1.25, 273.15), _ => return None });
    if let (Some(a), Some(b)) = (warm(from), warm(to)) {
        return Ok(if from == to { x } else { (x * a.0 + a.1 - b.1) / b.0 });
    }
    match (unit(from), unit(to)) {
        (Some(a), Some(b)) if a.0 == b.0 => Ok(x * a.1 / b.1),
        _ => Err(ErrorKind::NA),
    }
}

/* ── that ask about places or answer with lists ─────────────── */

fn list<'s>(rows: usize, cols: usize, v: Vec<Value>) -> Arg<'s> {
    Arg::Range(Rc::new(Grid::own(rows, cols, v)))
}

const MOST: usize = 400_000;

/// The answer of those that look at where their arguments are, or come to several values;
/// `None`: another kind.
pub(crate) fn call<'s>(ev: &Eval<'s>, name: &str, raw: &[Expr]) -> Out<Option<Arg<'s>>> {
    let has = |a: usize, b: usize| if (a..=b).contains(&raw.len()) { Ok(()) } else { Err(VALUE) };
    let one = |i: usize| ev.eval(&raw[i]);
    let grid = |i: usize| ev.eval(&raw[i]).grid();
    let missing = |i: usize| raw.get(i).is_none_or(|e| matches!(e, Expr::Missing));
    let or = |i: usize, d: f64| if missing(i) { Ok(d) } else { num(one(i).one()) };
    let on = |i: usize, d: bool| if missing(i) { Ok(d) } else { truth(one(i).one()) };
    let text = |s: String| Ok(Some(Arg::Val(Value::Text(s))));
    let number = |n: f64| Ok(Some(Arg::Val(Value::Number(n))));
    match name {
        "FORMULATEXT" => {
            has(1, 1)?;
            let (a, _) = ev.place(&raw[0]).ok_or(VALUE)?;
            text(format!("={}", ev.formula(a).ok_or(ErrorKind::NA)?.trim_start_matches('=')))
        }
        "SHEET" => {
            has(0, 1)?;
            let Some(e) = raw.first() else { return number(f64::from(ev.at.get().sheet) + 1.0) };
            if let Some((a, _)) = ev.place(e) {
                return number(f64::from(a.sheet) + 1.0);
            }
            number(f64::from(ev.sheet(&word(ev.eval(e).one())?).ok_or(ErrorKind::NA)?) + 1.0)
        }
        "SHEETS" => {
            has(0, 1)?;
            number(if raw.is_empty() { ev.sheets() as f64 } else { 1.0 })
        }
        "AREAS" => {
            has(1, 1)?;
            if let Expr::Areas(v) = &raw[0] {
                return number(v.len() as f64);
            }
            ev.place(&raw[0]).ok_or(VALUE)?;
            number(1.0)
        }
        "ISREF" => {
            has(1, 1)?;
            Ok(Some(Arg::Val(Value::Bool(ev.place(&raw[0]).is_some()))))
        }
        "CELL" => {
            has(1, 2)?;
            let what = word(one(0).one())?.to_uppercase();
            let at = match raw.get(1) {
                Some(e) => ev.place(e).ok_or(VALUE)?.0,
                None => ev.at.get(),
            };
            match what.as_str() {
                "COL" => number(f64::from(at.col) + 1.0),
                "ROW" => number(f64::from(at.row)),
                "SHEET" => number(f64::from(at.sheet) + 1.0),
                "ADDRESS" => {
                    let sheet = if at.sheet == ev.at.get().sheet { String::new() } else { format!("{}!", quote_sheet(&ev.sheet_name(at.sheet))) };
                    text(format!("{sheet}${}${}", col_name(at.col), at.row))
                }
                "CONTENTS" => Ok(Some(Arg::Val(match ev.cell(at) {
                    Value::Empty => Value::Number(0.0),
                    v => v.clone(),
                }))),
                "TYPE" => text(match ev.cell(at) { Value::Empty => "b", Value::Text(_) => "l", _ => "v" }.into()),
                _ => Err(VALUE),
            }
        }
        "DSUM" | "DAVERAGE" | "DCOUNT" | "DCOUNTA" | "DMAX" | "DMIN" | "DPRODUCT" | "DGET" | "DSTDEV" | "DSTDEVP" | "DVAR" | "DVARP" => {
            has(3, 3)?;
            database(name, &grid(0), &one(1), &grid(2)).map(|v| Some(Arg::Val(v)))
        }
        "TRANSPOSE" => {
            has(1, 1)?;
            let g = grid(0);
            let (r, c) = if g.size() > MOST { g.used } else { (g.rows, g.cols) };
            let mut v = Vec::with_capacity(r * c);
            for j in 0..c {
                for i in 0..r {
                    v.push(g.get(i, j).cloned().unwrap_or(Value::Empty));
                }
            }
            Ok(Some(list(c, r, v)))
        }
        "MMULT" => {
            has(2, 2)?;
            let (a, b) = (matrix(&grid(0))?, matrix(&grid(1))?);
            if a[0].len() != b.len() || a.len() * b[0].len() > MOST {
                return Err(VALUE);
            }
            Ok(Some(told(&a.iter().map(|r| (0..b[0].len()).map(|j| r.iter().zip(&b).map(|(x, y)| x * y[j]).sum()).collect()).collect::<Vec<Vec<f64>>>())?))
        }
        "MINVERSE" => {
            has(1, 1)?;
            let m = matrix(&grid(0))?;
            if m.first().is_some_and(|r| r.len() != m.len()) {
                return Err(VALUE);
            }
            Ok(Some(told(&inverted(m).ok_or(NUM)?.0)?))
        }
        "MUNIT" => {
            has(1, 1)?;
            let n = num(one(0).one())?.trunc();
            if !(1.0..=600.0).contains(&n) {
                return Err(VALUE);
            }
            let n = n as usize;
            Ok(Some(told(&(0..n).map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect()).collect::<Vec<Vec<f64>>>())?))
        }
        "FREQUENCY" => {
            has(2, 2)?;
            let numbers = |g: &Grid| -> Out<Vec<f64>> {
                let mut v = Vec::new();
                for x in g.iter() {
                    match x {
                        Value::Number(n) => v.push(*n),
                        Value::Error(k) => return Err(*k),
                        _ => {}
                    }
                }
                Ok(v)
            };
            // A word written there is no list of numbers; one in a cell counts as none.
            let given = one(0);
            if matches!(given, Arg::Val(Value::Text(_) | Value::Bool(_))) {
                return Err(VALUE);
            }
            let (mut data, bins) = (numbers(&given.grid())?, numbers(&grid(1))?);
            data.sort_by(f64::total_cmp);
            let upto = |x: f64| data.partition_point(|d| *d <= x);
            let mut order: Vec<usize> = (0..bins.len()).collect();
            order.sort_by(|a, b| bins[*a].total_cmp(&bins[*b]));
            let mut v = vec![Value::Number(0.0); bins.len() + 1];
            let mut before = 0;
            for i in order {
                let n = upto(bins[i]);
                v[i] = Value::Number((n - before) as f64);
                before = n;
            }
            v[bins.len()] = Value::Number((data.len() - before) as f64);
            Ok(Some(list(v.len(), 1, v)))
        }
        "MODE.MULT" => {
            let mut v: Vec<f64> = Vec::new();
            for i in 0..raw.len() {
                v.extend(grid(i).iter().filter_map(|x| if let Value::Number(n) = x { Some(*n) } else { None }));
            }
            let mut s = v.clone();
            s.sort_by(f64::total_cmp);
            let count = |x: f64| s.partition_point(|y| *y <= x) - s.partition_point(|y| *y < x);
            let most = v.iter().map(|x| count(*x)).max().unwrap_or(0);
            if most < 2 {
                return Err(ErrorKind::NA);
            }
            let mut out: Vec<f64> = Vec::new();
            for x in v {
                if count(x) == most && !out.contains(&x) {
                    out.push(x);
                }
            }
            Ok(Some(list(out.len(), 1, out.into_iter().map(Value::Number).collect())))
        }
        "LINEST" | "LOGEST" | "TREND" | "GROWTH" => {
            has(1, 4)?;
            regression(name, &grid(0), (!missing(1)).then(|| grid(1)).as_deref(), (matches!(name, "TREND" | "GROWTH") && !missing(2)).then(|| grid(2)).as_deref(), if matches!(name, "TREND" | "GROWTH") { on(3, true)? } else { on(2, true)? }, !matches!(name, "TREND" | "GROWTH") && on(3, false)?).map(Some)
        }
        "SEQUENCE" | "RANDARRAY" => {
            has(0, 5)?;
            let (r, c) = (or(0, 1.0)?.trunc(), or(1, 1.0)?.trunc());
            if r < 1.0 || c < 1.0 || r * c > MOST as f64 {
                return Err(VALUE);
            }
            let (a, b, whole) = (or(2, if name == "SEQUENCE" { 1.0 } else { 0.0 })?, or(3, 1.0)?, on(4, false)?);
            let v = (0..(r * c) as usize).map(|i| Value::Number(if name == "SEQUENCE" { a + b * i as f64 } else if whole { a + (ev.roll() * (b - a + 1.0)).floor() } else { a + ev.roll() * (b - a) })).collect();
            Ok(Some(list(r as usize, c as usize, v)))
        }
        "SORT" => {
            has(1, 4)?;
            let g = grid(0);
            let sideways = on(3, false)?;
            let (at, way) = (if missing(1) { None } else { Some(one(1).grid()) }, if missing(2) { None } else { Some(one(2).grid()) });
            let table = lines(&g, sideways);
            let keys: Vec<(usize, bool)> = match at {
                None => vec![(0, way.is_some_and(|w| num(w.at(0)).is_ok_and(|n| n < 0.0)))],
                Some(a) => a.iter().enumerate().map(|(i, k)| Ok((num(k)?.trunc() as i64 - 1, way.as_ref().is_some_and(|w| num(w.at(i.min(w.held().max(1) - 1))).is_ok_and(|n| n < 0.0))))).map(|k: Out<(i64, bool)>| k.and_then(|k| usize::try_from(k.0).map(|i| (i, k.1)).map_err(|_| VALUE))).collect::<Out<_>>()?,
            };
            if table.first().is_some_and(|l| keys.iter().any(|k| k.0 >= l.len())) {
                return Err(VALUE);
            }
            let mut order: Vec<usize> = (0..table.len()).collect();
            order.sort_by(|a, b| keys.iter().map(|(k, down)| ordered(&table[*a][*k], &table[*b][*k], *down)).find(|o| o.is_ne()).unwrap_or(Ordering::Equal));
            Ok(Some(unlined(order.into_iter().map(|i| table[i].clone()).collect(), sideways)))
        }
        "SORTBY" => {
            has(2, 60)?;
            let g = grid(0);
            let first = grid(1);
            let sideways = first.rows == 1 && first.cols > 1;
            let table = lines(&g, sideways);
            let mut keys = Vec::new();
            for i in (1..raw.len()).step_by(2) {
                let k: Vec<Value> = grid(i).iter().cloned().collect();
                if k.len() > table.len() {
                    return Err(VALUE);
                }
                keys.push((k, or(i + 1, 1.0)? < 0.0));
            }
            let mut order: Vec<usize> = (0..table.len()).collect();
            order.sort_by(|a, b| keys.iter().map(|(k, down)| ordered(k.get(*a).unwrap_or(&EMPTY), k.get(*b).unwrap_or(&EMPTY), *down)).find(|o| o.is_ne()).unwrap_or(Ordering::Equal));
            Ok(Some(unlined(order.into_iter().map(|i| table[i].clone()).collect(), sideways)))
        }
        "UNIQUE" => {
            has(1, 3)?;
            let (sideways, once) = (on(1, false)?, on(2, false)?);
            let table = lines(&grid(0), sideways);
            let mut seen: std::collections::HashMap<Vec<String>, usize> = std::collections::HashMap::new();
            let mut out: Vec<(Vec<Value>, usize)> = Vec::new();
            for l in table {
                // Kinds apart, letters big or small alike.
                let key: Vec<String> = l.iter().map(|v| format!("{}{}", kind(v), v.to_text().to_lowercase())).collect();
                match seen.get(&key) {
                    Some(i) => out[*i].1 += 1,
                    None => {
                        seen.insert(key, out.len());
                        out.push((l, 1));
                    }
                }
            }
            let out: Vec<Vec<Value>> = out.into_iter().filter(|l| !once || l.1 == 1).map(|l| l.0).collect();
            if out.is_empty() { Err(ErrorKind::NA) } else { Ok(Some(unlined(out, sideways))) }
        }
        "FILTER" => {
            has(2, 3)?;
            let (g, w) = (grid(0), grid(1));
            let sideways = w.rows == 1 && g.rows != 1 || w.rows == 1 && g.rows == 1 && w.cols > 1;
            if if sideways { w.cols != g.cols } else { w.rows != g.rows || w.cols != 1 } {
                return Err(VALUE);
            }
            let mut out = Vec::new();
            for (i, l) in lines(&g, sideways).into_iter().enumerate() {
                if truth(if sideways { w.get(0, i) } else { w.get(i, 0) }.unwrap_or(&EMPTY))? {
                    out.push(l);
                }
            }
            if out.is_empty() {
                return if missing(2) { Err(ErrorKind::NA) } else { Ok(Some(one(2))) };
            }
            Ok(Some(unlined(out, sideways)))
        }
        "VSTACK" | "HSTACK" => {
            let mut out: Vec<Vec<Value>> = Vec::new();
            for i in 0..raw.len() {
                out.extend(lines(&grid(i), name == "HSTACK"));
            }
            let wide = out.iter().map(Vec::len).max().ok_or(VALUE)?;
            out.iter_mut().for_each(|l| l.resize(wide, Value::Error(ErrorKind::NA)));
            Ok(Some(unlined(out, name == "HSTACK")))
        }
        "TAKE" | "DROP" => {
            has(2, 3)?;
            let g = grid(0);
            let part = |n: f64, len: usize| {
                let k = (n.abs().trunc() as usize).min(len);
                match (name == "TAKE", n < 0.0) {
                    (true, false) => 0..k,
                    (true, true) => len - k..len,
                    (false, false) => k..len,
                    (false, true) => 0..len - k,
                }
            };
            let rows = if missing(1) { 0..g.rows } else { part(or(1, 0.0)?, g.rows) };
            let cols = if missing(2) { 0..g.cols } else { part(or(2, 0.0)?, g.cols) };
            if rows.is_empty() || cols.is_empty() || rows.len().saturating_mul(cols.len()) > MOST {
                return Err(VALUE);
            }
            let v = rows.clone().flat_map(|r| cols.clone().map(move |c| (r, c))).map(|(r, c)| g.get(r, c).cloned().unwrap_or(Value::Empty)).collect();
            Ok(Some(list(rows.len(), cols.len(), v)))
        }
        "CHOOSECOLS" | "CHOOSEROWS" => {
            has(2, 250)?;
            let table = lines(&grid(0), name == "CHOOSECOLS");
            let mut out = Vec::new();
            for i in 1..raw.len() {
                for v in grid(i).iter() {
                    let n = num(v)?.trunc() as i64;
                    let at = if n < 0 { table.len() as i64 + n } else { n - 1 };
                    out.push(usize::try_from(at).ok().and_then(|i| table.get(i)).ok_or(VALUE)?.clone());
                }
            }
            Ok(Some(unlined(out, name == "CHOOSECOLS")))
        }
        "TOCOL" | "TOROW" => {
            has(1, 3)?;
            let skip = or(1, 0.0)?;
            let all = lines(&grid(0), on(2, false)?).into_iter().flatten();
            let v: Vec<Value> = all.filter(|v| !((skip == 1.0 || skip == 3.0) && *v == Value::Empty || skip >= 2.0 && matches!(v, Value::Error(_)))).collect();
            if v.is_empty() {
                return Err(ErrorKind::NA);
            }
            Ok(Some(if name == "TOCOL" { list(v.len(), 1, v) } else { list(1, v.len(), v) }))
        }
        "WRAPROWS" | "WRAPCOLS" => {
            has(2, 3)?;
            let n = or(1, 0.0)?.trunc();
            if n < 1.0 {
                return Err(NUM);
            }
            let pad = if missing(2) { Value::Error(ErrorKind::NA) } else { one(2).one().clone() };
            let v: Vec<Value> = lines(&grid(0), false).into_iter().flatten().collect();
            let mut out: Vec<Vec<Value>> = v.chunks(n as usize).map(<[Value]>::to_vec).collect();
            let wide = out.first().map_or(1, Vec::len);
            out.iter_mut().for_each(|l| l.resize(wide, pad.clone()));
            Ok(Some(unlined(out, name == "WRAPCOLS")))
        }
        "TEXTSPLIT" => {
            has(2, 6)?;
            let t = word(one(0).one())?;
            let ends = |i: usize| -> Out<Vec<String>> { if missing(i) { Ok(Vec::new()) } else { grid(i).iter().map(word).collect() } };
            let (cols, rows, bare) = (ends(1)?, ends(2)?, on(3, false)?);
            let cut = |t: &str, by: &[String]| -> Vec<String> {
                let mut out = vec![String::new()];
                let mut rest = t;
                while !rest.is_empty() {
                    if let Some(b) = by.iter().filter(|b| !b.is_empty()).find(|b| rest.starts_with(b.as_str())) {
                        out.push(String::new());
                        rest = &rest[b.len()..];
                        continue;
                    }
                    let c = rest.chars().next().unwrap_or(' ');
                    out.last_mut().expect("one").push(c);
                    rest = &rest[c.len_utf8()..];
                }
                out.into_iter().filter(|s| !bare || !s.is_empty()).collect()
            };
            let pad = if missing(5) { Value::Error(ErrorKind::NA) } else { one(5).one().clone() };
            let mut out: Vec<Vec<Value>> = cut(&t, &rows).iter().map(|r| cut(r, &cols).into_iter().map(Value::Text).collect()).collect();
            let wide = out.iter().map(Vec::len).max().unwrap_or(1).max(1);
            out.iter_mut().for_each(|l| l.resize(wide, pad.clone()));
            Ok(Some(unlined(out, false)))
        }
        "TEXTBEFORE" | "TEXTAFTER" => {
            has(2, 6)?;
            let (t, by, nth) = (word(one(0).one())?, word(one(1).one())?, or(2, 1.0)?.trunc());
            let (hay, pin) = if on(3, false)? { (t.to_lowercase(), by.to_lowercase()) } else { (t.clone(), by) };
            if nth == 0.0 || hay.len() != t.len() {
                return Err(VALUE);
            }
            let all: Vec<usize> = if pin.is_empty() { vec![if (nth > 0.0) == (name == "TEXTBEFORE") { 0 } else { t.len() }] } else { hay.match_indices(&pin).map(|m| m.0).collect() };
            let at = if nth > 0.0 { all.get(nth as usize - 1) } else { all.len().checked_sub(-nth as usize).and_then(|i| all.get(i)) };
            match at {
                Some(i) => text(if name == "TEXTBEFORE" { t[..*i].into() } else { t[i + pin.len()..].into() }),
                None if !missing(5) => Ok(Some(one(5))),
                None => Err(ErrorKind::NA),
            }
        }
        _ => Ok(None),
    }
}

fn kind(v: &Value) -> char {
    match v {
        Value::Number(_) => 'n',
        Value::Text(_) => 't',
        Value::Bool(_) => 'b',
        Value::Error(_) => 'e',
        Value::Empty => ' ',
    }
}

/// Empty ones last, whichever way.
fn ordered(a: &Value, b: &Value, down: bool) -> Ordering {
    match (*a == Value::Empty, *b == Value::Empty) {
        (true, true) => Ordering::Equal,
        (true, _) => Ordering::Greater,
        (_, true) => Ordering::Less,
        _ => if down { compare(b, a) } else { compare(a, b) },
    }
}

/// Its rows, or its columns.
fn lines(g: &Grid, sideways: bool) -> Vec<Vec<Value>> {
    let (r, c) = if g.size() > MOST { (g.used.0, g.used.1) } else { (g.rows, g.cols) };
    let at = |i: usize, j: usize| g.get(i, j).cloned().unwrap_or(Value::Empty);
    if sideways { (0..c).map(|j| (0..r).map(|i| at(i, j)).collect()).collect() } else { (0..r).map(|i| (0..c).map(|j| at(i, j)).collect()).collect() }
}

fn unlined<'s>(l: Vec<Vec<Value>>, sideways: bool) -> Arg<'s> {
    let (n, wide) = (l.len(), l.first().map_or(0, Vec::len));
    if !sideways {
        return list(n, wide, l.into_iter().flatten().collect());
    }
    let v = (0..wide).flat_map(|i| l.iter().map(move |c| c[i].clone())).collect();
    list(wide, n, v)
}

fn told<'s>(m: &[Vec<f64>]) -> Out<Arg<'s>> {
    let v = m.iter().flatten().map(|x| finite(*x)).collect::<Out<Vec<_>>>()?;
    Ok(list(m.len(), m.first().map_or(0, Vec::len), v))
}

/// All of it as numbers.
fn matrix(g: &Grid) -> Out<Vec<Vec<f64>>> {
    if g.size() > MOST || g.size() == 0 {
        return Err(VALUE);
    }
    (0..g.rows).map(|r| (0..g.cols).map(|c| match g.get(r, c) { Some(Value::Number(n)) => Ok(*n), Some(Value::Error(k)) => Err(*k), _ => Err(VALUE) }).collect()).collect()
}

/// The inverse and the determinant; `None`: there is none.
fn inverted(mut a: Vec<Vec<f64>>) -> Option<(Vec<Vec<f64>>, f64)> {
    let n = a.len();
    if a.iter().any(|r| r.len() != n) || n > 600 {
        return None;
    }
    let mut b: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect()).collect();
    let mut det = 1.0;
    let size = a.iter().flatten().fold(0f64, |m, x| m.max(x.abs()));
    for i in 0..n {
        let p = (i..n).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs()))?;
        if a[p][i].abs() <= size * 1e-15 {
            return None;
        }
        if p != i {
            a.swap(p, i);
            b.swap(p, i);
            det = -det;
        }
        let d = a[i][i];
        det *= d;
        a[i].iter_mut().chain(&mut b[i]).for_each(|x| *x /= d);
        for r in 0..n {
            let k = a[r][i];
            if r != i && k != 0.0 {
                for c in 0..n {
                    let (x, y) = (a[i][c], b[i][c]);
                    a[r][c] -= k * x;
                    b[r][c] -= k * y;
                }
            }
        }
    }
    Some((b, det))
}

/// The line, or the curve, nearest to the points.
fn regression<'s>(name: &str, ys: &Grid, xs: Option<&Grid>, new: Option<&Grid>, free: bool, stats: bool) -> Out<Arg<'s>> {
    let curve = matches!(name, "LOGEST" | "GROWTH");
    let ym = matrix(ys)?;
    let lying = ys.rows == 1 && ys.cols > 1;
    let mut y: Vec<f64> = ym.iter().flatten().copied().collect();
    if curve {
        if y.iter().any(|v| *v <= 0.0) {
            return Err(NUM);
        }
        y.iter_mut().for_each(|v| *v = v.ln());
    }
    let n = y.len();
    let count = |k: usize| (1..=k).map(|i| vec![i as f64]).collect::<Vec<_>>();
    let turned = |m: Vec<Vec<f64>>| (0..m[0].len()).map(|j| m.iter().map(|r| r[j]).collect::<Vec<f64>>()).collect::<Vec<_>>();
    // Every point's own row.
    let read = |g: &Grid, wide: Option<usize>| -> Out<Vec<Vec<f64>>> {
        let m = matrix(g)?;
        Ok(match wide {
            None if g.rows == ys.rows && g.cols == ys.cols => m.into_iter().flatten().map(|x| vec![x]).collect(),
            None if lying && g.cols == n => turned(m),
            None if g.rows == n => m,
            None => return Err(ErrorKind::Ref),
            Some(1) => m.into_iter().flatten().map(|x| vec![x]).collect(),
            Some(k) if lying && g.rows == k => turned(m),
            Some(k) if g.cols == k => m,
            _ => return Err(ErrorKind::Ref),
        })
    };
    let x = xs.map_or_else(|| Ok(count(n)), |g| read(g, None))?;
    let k = x[0].len();
    let mean = |v: &mut dyn Iterator<Item = f64>| if free { v.sum::<f64>() / n as f64 } else { 0.0 };
    let mx: Vec<f64> = (0..k).map(|j| mean(&mut x.iter().map(|r| r[j]))).collect();
    let my = mean(&mut y.iter().copied());
    let xx: Vec<Vec<f64>> = (0..k).map(|a| (0..k).map(|b| x.iter().map(|r| (r[a] - mx[a]) * (r[b] - mx[b])).sum()).collect()).collect();
    let xy: Vec<f64> = (0..k).map(|a| x.iter().zip(&y).map(|(r, y)| (r[a] - mx[a]) * (y - my)).sum()).collect();
    let (inv, _) = inverted(xx).ok_or(NUM)?;
    let m: Vec<f64> = inv.iter().map(|r| r.iter().zip(&xy).map(|(a, b)| a * b).sum()).collect();
    let b = my - m.iter().zip(&mx).map(|(a, b)| a * b).sum::<f64>();
    let at = |r: &[f64]| b + m.iter().zip(r).map(|(a, b)| a * b).sum::<f64>();
    if matches!(name, "TREND" | "GROWTH") {
        let to = match new {
            Some(g) => read(g, Some(k))?,
            None => x,
        };
        let v: Vec<Value> = to.iter().map(|r| finite(if curve { at(r).exp() } else { at(r) })).collect::<Out<_>>()?;
        let shape = match new {
            Some(g) if k == 1 => (g.rows, g.cols),
            _ if lying => (1, v.len()),
            _ if new.is_none() => (ys.rows, ys.cols),
            _ => (v.len(), 1),
        };
        return Ok(list(shape.0, shape.1, v));
    }
    let tell = |v: f64| if curve { v.exp() } else { v };
    let mut out = vec![m.iter().rev().map(|v| finite(tell(*v))).chain([finite(tell(b))]).collect::<Out<Vec<Value>>>()?];
    if stats {
        let off: f64 = x.iter().zip(&y).map(|(r, y)| (y - at(r)) * (y - at(r))).sum();
        let all: f64 = y.iter().map(|y| (y - my) * (y - my)).sum();
        let df = n as f64 - k as f64 - f64::from(u8::from(free));
        let var = off / df;
        let or = |v: f64, k: ErrorKind| if v.is_finite() { Value::Number(v) } else { Value::Error(k) };
        let own = (0..k).rev().map(|i| or((var * inv[i][i]).sqrt(), NUM));
        let base = 1.0 / n as f64 + (0..k).map(|i| (0..k).map(|j| mx[i] * inv[i][j] * mx[j]).sum::<f64>()).sum::<f64>();
        out.push(own.chain([if free { or((var * base).sqrt(), NUM) } else { Value::Error(ErrorKind::NA) }]).collect());
        for two in [[or((all - off) / all, NUM), or(var.sqrt(), NUM)], [or((all - off) / k as f64 / var, NUM), or(df, NUM)], [or(all - off, NUM), or(off, NUM)]] {
            let mut l = two.to_vec();
            l.resize(k + 1, Value::Error(ErrorKind::NA));
            out.push(l);
        }
    }
    Ok(unlined(out, false))
}

/// `DSUM(table; column; conditions)` and the others.
fn database(name: &str, g: &Grid, field: &Arg, asked: &Grid) -> Out<Value> {
    let head = |s: &str, g: &Grid| (0..g.used.1).find(|c| g.get(0, *c).is_some_and(|v| v.to_text().trim().eq_ignore_ascii_case(s.trim())));
    let col = match field.one() {
        Value::Empty => None,
        Value::Text(s) => Some(head(s, g).ok_or(VALUE)?),
        v => Some(num(v)?.trunc()).filter(|n| *n != 0.0).map(|n| if n >= 1.0 && n <= g.cols as f64 { Ok(n as usize - 1) } else { Err(VALUE) }).transpose()?,
    };
    if col.is_none() && !matches!(name, "DCOUNT" | "DCOUNTA") {
        return Err(VALUE);
    }
    // Those of a row all, of the rows any.
    let any: Vec<Vec<(usize, Criterion)>> = (1..asked.rows.min(asked.used.0.max(2)))
        .map(|r| (0..asked.used.1).filter_map(|c| {
            let v = asked.get(r, c).filter(|v| **v != Value::Empty)?;
            Some((head(&asked.get(0, c)?.to_text(), g)?, Criterion::new(v)))
        }).collect())
        .collect();
    let rows = (1..g.used.0).filter(|r| any.iter().any(|all| all.iter().all(|(c, k)| k.matches(g.get(*r, *c).unwrap_or(&EMPTY)))));
    let mut found = Vec::new();
    let mut n = 0usize;
    for r in rows {
        n += 1;
        if let Some(v) = col.and_then(|c| g.get(r, c)).filter(|v| **v != Value::Empty) {
            found.push(v.clone());
        }
    }
    let numbers = || -> Out<Vec<f64>> { found.iter().filter_map(|v| match v { Value::Number(n) => Some(Ok(*n)), Value::Error(k) => Some(Err(*k)), _ => None }).collect() };
    match name {
        "DCOUNT" => finite(if col.is_none() { n } else { found.iter().filter(|v| matches!(v, Value::Number(_))).count() } as f64),
        "DCOUNTA" => finite(if col.is_none() { n } else { found.len() } as f64),
        "DGET" => match found.as_slice() {
            [] => Err(VALUE),
            [v] => Ok(v.clone()),
            _ => Err(NUM),
        },
        _ => finite(crate::functions::aggregate(&name[1..], numbers()?)?),
    }
}

/* ── of ranges ──────────────────────────────────────────────── */

fn numbers(a: &Arg) -> Out<Vec<f64>> {
    let mut out = Vec::new();
    let mut bad = None;
    a.each(&mut |v| match v {
        Value::Number(n) => out.push(*n),
        Value::Error(k) => bad = bad.or(Some(*k)),
        _ => {}
    });
    bad.map_or(Ok(out), Err)
}

fn moments(v: &[f64]) -> (f64, f64, f64) {
    let n = v.len() as f64;
    let m = v.iter().sum::<f64>() / n;
    (n, m, v.iter().map(|x| (x - m) * (x - m)).sum())
}

pub fn of_lists(name: &str, args: &[Arg]) -> Out<Value> {
    let few = |a: usize, b: usize| if (a..=b).contains(&args.len()) { Ok(()) } else { Err(VALUE) };
    let n = |i: usize| args.get(i).ok_or(VALUE).and_then(|a| num(a.one()));
    let or = |i: usize, d: f64| match args.get(i) {
        None | Some(Arg::Missing) => Ok(d),
        Some(a) => num(a.one()),
    };
    let all = || -> Out<Vec<f64>> {
        let mut v = Vec::new();
        for a in args {
            if let Arg::Val(x) = a { v.push(num(x)?) } else { v.extend(numbers(a)?) }
        }
        Ok(v)
    };
    let need = |ok: bool, k: ErrorKind| if ok { Ok(()) } else { Err(k) };
    let r = match name {
        "NETWORKDAYS.INTL" | "WORKDAY.INTL" => return working_days(name, args),
        "SKEW" | "SKEW.P" | "KURT" => {
            let v = all()?;
            let (k, m, s) = moments(&v);
            need(k >= if name == "KURT" { 4.0 } else { 3.0 } && s > 0.0, ErrorKind::Div0)?;
            let d = (s / if name == "SKEW.P" { k } else { k - 1.0 }).sqrt();
            let sum = |p: i32| v.iter().map(|x| ((x - m) / d).powi(p)).sum::<f64>();
            match name {
                "SKEW" => k / ((k - 1.0) * (k - 2.0)) * sum(3),
                "SKEW.P" => sum(3) / k,
                _ => k * (k + 1.0) / ((k - 1.0) * (k - 2.0) * (k - 3.0)) * sum(4) - 3.0 * (k - 1.0) * (k - 1.0) / ((k - 2.0) * (k - 3.0)),
            }
        }
        "STDEVA" | "STDEVPA" | "VARA" | "VARPA" => {
            let v = crate::functions::all_numbers(args)?;
            return finite(crate::functions::aggregate(match name { "STDEVA" => "STDEV", "STDEVPA" => "STDEVP", "VARA" => "VAR", _ => "VARP" }, v)?);
        }
        "MULTINOMIAL" => {
            let v: Vec<f64> = all()?.into_iter().map(f64::trunc).collect();
            need(v.iter().all(|x| *x >= 0.0), NUM)?;
            let mut sum = 0.0;
            v.iter().fold(1.0, |a, x| {
                sum += x;
                a * choose(sum, *x)
            })
        }
        "COVAR" | "COVARIANCE.P" | "COVARIANCE.S" | "PEARSON" | "STEYX" => {
            few(2, 2)?;
            let p = crate::functions::both(&args[0], &args[1])?;
            if name == "PEARSON" {
                return finite(crate::functions::correl(&p)?);
            }
            let k = p.len() as f64;
            let (mx, my) = (p.iter().map(|q| q.0).sum::<f64>() / k, p.iter().map(|q| q.1).sum::<f64>() / k);
            let sum = |f: &dyn Fn(f64, f64) -> f64| p.iter().map(|q| f(q.0 - mx, q.1 - my)).sum::<f64>();
            let less = match name { "COVARIANCE.S" => 1.0, "STEYX" => 2.0, _ => 0.0 };
            need(k > less, ErrorKind::Div0)?;
            if name == "STEYX" { ((sum(&|a, _| a * a) - sum(&|a, b| a * b).powi(2) / sum(&|_, b| b * b)) / (k - 2.0)).sqrt() } else { sum(&|a, b| a * b) / (k - less) }
        }
        "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2" => {
            few(2, 2)?;
            let p = crate::functions::both(&args[0], &args[1])?;
            need(!p.is_empty(), ErrorKind::Div0)?;
            p.iter().map(|(x, y)| match name { "SUMX2MY2" => x * x - y * y, "SUMX2PY2" => x * x + y * y, _ => (x - y) * (x - y) }).sum()
        }
        "SERIESSUM" => {
            few(4, 4)?;
            let (x, a, step) = (n(0)?, n(1)?, n(2)?);
            numbers(&args[3])?.iter().enumerate().map(|(i, c)| c * x.powf(a + step * i as f64)).sum()
        }
        "PERCENTILE.EXC" | "QUARTILE.EXC" => {
            few(2, 2)?;
            let k = if name.starts_with('Q') { n(1)?.trunc() / 4.0 } else { n(1)? };
            exclusive(numbers(&args[0])?, k)?
        }
        "PERCENTRANK" | "PERCENTRANK.INC" | "PERCENTRANK.EXC" => {
            few(2, 3)?;
            let mut v = numbers(&args[0])?;
            v.sort_by(f64::total_cmp);
            let (x, digits) = (n(1)?, or(2, 3.0)?.trunc());
            need(!v.is_empty() && digits >= 1.0, NUM)?;
            need(x >= v[0] && x <= v[v.len() - 1], ErrorKind::NA)?;
            let lo = v.partition_point(|y| *y < x);
            // How many are below, and how far to the next.
            let at = if v[lo] == x { lo as f64 } else { lo as f64 - 1.0 + (x - v[lo - 1]) / (v[lo] - v[lo - 1]) };
            let r = if name.ends_with("EXC") { (at + 1.0) / (v.len() as f64 + 1.0) } else if v.len() == 1 { 1.0 } else { at / (v.len() as f64 - 1.0) };
            crate::functions::round(r, digits.min(15.0), "ROUNDDOWN")
        }
        "TRIMMEAN" => {
            few(2, 2)?;
            let mut v = numbers(&args[0])?;
            let p = n(1)?;
            need(!v.is_empty() && (0.0..1.0).contains(&p), NUM)?;
            v.sort_by(f64::total_cmp);
            let cut = (v.len() as f64 * p / 2.0).floor() as usize;
            let v = &v[cut..v.len() - cut];
            v.iter().sum::<f64>() / v.len() as f64
        }
        "PROB" => {
            few(3, 4)?;
            let p = crate::functions::both(&args[0], &args[1])?;
            let (lo, hi) = (n(2)?, or(3, n(2)?)?);
            need(p.iter().all(|q| q.1 > 0.0 && q.1 <= 1.0) && (p.iter().map(|q| q.1).sum::<f64>() - 1.0).abs() < 1e-7, NUM)?;
            p.iter().filter(|q| (lo.min(hi)..=lo.max(hi)).contains(&q.0)).map(|q| q.1).sum()
        }
        "Z.TEST" | "ZTEST" => {
            few(2, 3)?;
            let v = numbers(&args[0])?;
            let (k, m, s) = moments(&v);
            let d = or(2, (s / (k - 1.0)).sqrt())?;
            need(k >= 1.0, ErrorKind::NA)?;
            need(d > 0.0, ErrorKind::Div0)?;
            normal(-(m - n(1)?) / (d / k.sqrt()))
        }
        "F.TEST" | "FTEST" => {
            few(2, 2)?;
            let (a, b) = (numbers(&args[0])?, numbers(&args[1])?);
            let ((k, _, s), (l, _, t)) = (moments(&a), moments(&b));
            need(k >= 2.0 && l >= 2.0 && s > 0.0 && t > 0.0, ErrorKind::Div0)?;
            let f = (s / (k - 1.0)) / (t / (l - 1.0));
            2.0 * f_above(f, k - 1.0, l - 1.0).min(f_below(f, k - 1.0, l - 1.0))
        }
        "T.TEST" | "TTEST" => {
            few(4, 4)?;
            let (tails, how) = (n(2)?.trunc(), n(3)?.trunc());
            need((tails == 1.0 || tails == 2.0) && (1.0..=3.0).contains(&how), NUM)?;
            let (t, f) = if how == 1.0 {
                let d: Vec<f64> = crate::functions::both(&args[0], &args[1])?.iter().map(|p| p.0 - p.1).collect();
                let (k, m, s) = moments(&d);
                need(k > 1.0 && s > 0.0, ErrorKind::Div0)?;
                (m / (s / (k - 1.0) / k).sqrt(), k - 1.0)
            } else {
                let (a, b) = (numbers(&args[0])?, numbers(&args[1])?);
                let ((k, m, s), (l, o, t)) = (moments(&a), moments(&b));
                need(k > 1.0 && l > 1.0 && s + t > 0.0, ErrorKind::Div0)?;
                if how == 2.0 {
                    ((m - o) / ((s + t) / (k + l - 2.0) * (1.0 / k + 1.0 / l)).sqrt(), k + l - 2.0)
                } else {
                    let (p, q) = (s / (k - 1.0) / k, t / (l - 1.0) / l);
                    ((m - o) / (p + q).sqrt(), (p + q) * (p + q) / (p * p / (k - 1.0) + q * q / (l - 1.0)))
                }
            };
            tails * t_tail(t.abs(), f)
        }
        "CHISQ.TEST" | "CHITEST" => {
            few(2, 2)?;
            let (a, b) = (args[0].grid(), args[1].grid());
            need((a.rows, a.cols) == (b.rows, b.cols) && a.size() > 1, ErrorKind::NA)?;
            let p = crate::functions::both(&args[0], &args[1])?;
            need(p.iter().all(|q| q.1 != 0.0), ErrorKind::Div0)?;
            let sum: f64 = p.iter().map(|q| (q.0 - q.1) * (q.0 - q.1) / q.1).sum();
            let f = if a.rows > 1 && a.cols > 1 { (a.rows - 1) * (a.cols - 1) } else { a.size() - 1 };
            parts(f as f64 / 2.0, sum / 2.0).1
        }
        "MDETERM" => {
            few(1, 1)?;
            let m = matrix(&args[0].grid())?;
            need(m.len() == m[0].len(), VALUE)?;
            inverted(m).map_or(0.0, |m| m.1)
        }
        "FVSCHEDULE" => {
            few(2, 2)?;
            numbers(&args[1])?.iter().fold(n(0)?, |a, r| a * (1.0 + r))
        }
        "MIRR" => {
            few(3, 3)?;
            let (v, lent, put) = (numbers(&args[0])?, n(1)?, n(2)?);
            let k = v.len() as f64;
            let now = |r: f64, up: bool| v.iter().enumerate().filter(|x| (*x.1 > 0.0) == up).map(|(i, x)| x / (1.0 + r).powi(i as i32 + 1)).sum::<f64>();
            let (gain, paid) = (now(put, true), now(lent, false));
            need(gain != 0.0 && paid != 0.0 && k > 1.0, ErrorKind::Div0)?;
            (-gain * (1.0 + put).powf(k) / (paid * (1.0 + lent))).powf(1.0 / (k - 1.0)) - 1.0
        }
        "XNPV" | "XIRR" => {
            few(2, 3)?;
            let at = usize::from(name == "XNPV");
            let (v, d) = (numbers(&args[at])?, numbers(args.get(at + 1).ok_or(VALUE)?)?);
            need(!v.is_empty() && v.len() == d.len(), NUM)?;
            let first = d[0].floor();
            let worth = |r: f64| v.iter().zip(&d).map(|(v, d)| v / (1.0 + r).powf((d.floor() - first) / 365.0)).sum::<f64>();
            if name == "XNPV" {
                worth(n(0)?)
            } else {
                need(v.iter().any(|x| *x > 0.0) && v.iter().any(|x| *x < 0.0), NUM)?;
                return crate::functions::root(or(2, 0.1)?, worth);
            }
        }
        _ => return Err(ErrorKind::Name),
    };
    finite(r)
}

/// As `PERCENTILE.EXC`: the ends are not part of it.
pub fn exclusive(mut v: Vec<f64>, k: f64) -> Out<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len() as f64;
    let at = k * (n + 1.0);
    if v.is_empty() || k <= 0.0 || k >= 1.0 || at < 1.0 || at > n {
        return Err(NUM);
    }
    Ok(if v.len() == 1 { v[0] } else { percentile(&v, (at - 1.0) / (n - 1.0)) })
}

/// Working days with other days off: `NETWORKDAYS.INTL`, `WORKDAY.INTL`.
pub fn days_off(v: Option<&Value>) -> Out<[bool; 7]> {
    Ok(match v {
        None | Some(Value::Empty) => [false, false, false, false, false, true, true],
        Some(Value::Text(s)) if s.len() == 7 && s.bytes().all(|b| matches!(b, b'0' | b'1')) => {
            let b = s.as_bytes();
            std::array::from_fn(|i| b[i] == b'1')
        }
        Some(Value::Text(s)) if !matches!(parse_value(s), Value::Number(_)) => return Err(VALUE),
        Some(v) => {
            let n = num(v)?.trunc() as i64;
            match n {
                // Two days from Saturday on, or a single one from Sunday on.
                1..=7 => std::array::from_fn(|i| i as i64 == (n + 4) % 7 || i as i64 == (n + 5) % 7),
                11..=17 => std::array::from_fn(|i| i as i64 == (n - 5) % 7),
                _ => return Err(NUM),
            }
        }
    })
}

pub fn working_days(name: &str, args: &[Arg]) -> Out<Value> {
    if !(2..=4).contains(&args.len()) {
        return Err(VALUE);
    }
    let off = days_off(args.get(2).map(Arg::one))?;
    let free = args.get(3).map_or(Ok(Vec::new()), numbers)?;
    let works = |d: f64| !off[from_monday(d) as usize] && !free.iter().any(|f| f.floor() == d);
    let a = day(args[0].one())?.floor();
    if name == "NETWORKDAYS.INTL" {
        let b = day(args[1].one())?.floor();
        let (lo, hi) = (a.min(b), a.max(b));
        if hi - lo > 4_000_000.0 {
            return Err(NUM);
        }
        let n = (lo as i64..=hi as i64).filter(|d| works(*d as f64)).count() as f64;
        return finite(if a <= b { n } else { -n });
    }
    let n = num(args[1].one())?.trunc();
    if off.iter().all(|o| *o) || n.abs() > 1_000_000.0 {
        return Err(VALUE);
    }
    let (mut d, mut left) = (a, n.abs());
    while left > 0.0 {
        d += n.signum();
        left -= f64::from(u8::from(works(d)));
    }
    if d < 0.0 { Err(NUM) } else { finite(d) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, a: &[f64]) -> f64 {
        let v: Vec<Value> = a.iter().map(|x| Value::Number(*x)).collect();
        match of_one(name, &v.iter().collect::<Vec<_>>()) {
            Ok(Value::Number(n)) => n,
            o => panic!("{name}: {o:?}"),
        }
    }

    #[test]
    fn distributions_are_as_in_the_tables() {
        // From LibreOffice and Excel.
        for (name, a, want) in [
            ("CHISQINV", vec![0.93, 1.0], 3.28302028675954),
            ("CHISQDIST", vec![2.3, 15.0, 0.0], 0.000209862334569992),
            ("CHISQDIST", vec![1.5, 2.0], 0.527633447258985),
            ("BETADIST", vec![0.75, 3.0, 4.0], 0.96240234375),
            ("HYPGEOMDIST", vec![2.0, 2.0, 90.0, 100.0], 0.809090909090909),
            ("GAMMADIST", vec![2.0, 1.0, 1.0, 1.0], 0.864664716763387),
            ("F.DIST", vec![0.8, 8.0, 12.0, 0.0], 0.709528249878683),
            ("F.DIST", vec![0.8, 8.0, 12.0, 1.0], 0.385660356254188),
            ("FDIST", vec![0.8, 8.0, 12.0], 0.614339643745812),
            ("LOGNORMDIST", vec![0.1, 0.0, 1.0], 0.0106510993417001),
            ("POISSON", vec![60.0, 50.0, 1.0], 0.927839820186743),
            ("NORM.S.INV", vec![0.975], 1.95996398454005),
            ("NORM.S.DIST", vec![1.0, 1.0], 0.841344746068543),
            ("T.INV.2T", vec![0.05, 10.0], 2.22813885198627),
            ("T.DIST", vec![-1.0, 3.0, 1.0], 0.195501109477885),
            ("BINOM.DIST", vec![6.0, 10.0, 0.5, 1.0], 0.828125),
            ("BINOM.INV", vec![6.0, 0.5, 0.75], 4.0),
            ("NEGBINOM.DIST", vec![10.0, 5.0, 0.25, 0.0], 0.0550486603751779),
            ("WEIBULL", vec![105.0, 20.0, 100.0, 1.0], 0.929581390069277),
            ("GAMMALN", vec![4.5], 2.45373657084244),
            ("ERF", vec![0.745], 0.7079289200957377),
        ] {
            let got = one(name, &a);
            assert!((got - want).abs() <= 1e-12 * want.abs().max(1.0) + want.abs() * 1e-13, "{name}{a:?}: {got} for {want}");
        }
        // There and back.
        for p in [1e-10, 0.001, 0.3, 0.5, 0.9, 0.99999] {
            assert!((one("NORMSDIST", &[one("NORMSINV", &[p])]) / p - 1.0).abs() < 1e-11);
            assert!((one("F.DIST", &[one("F.INV", &[p, 5.0, 9.0]), 5.0, 9.0]) / p - 1.0).abs() < 1e-10);
            assert!((one("BETADIST", &[one("BETAINV", &[p, 2.0, 7.5]), 2.0, 7.5]) / p - 1.0).abs() < 1e-10);
        }
    }

    #[test]
    fn numbers_in_other_signs() {
        assert_eq!((roman(499, 0).as_str(), roman(499, 1).as_str(), roman(499, 2).as_str(), roman(499, 3).as_str(), roman(499, 4).as_str()), ("CDXCIX", "LDVLIV", "XDIX", "VDIV", "ID"));
        for x in [1, 4, 9, 14, 40, 90, 400, 1994, 2026, 3999] {
            assert_eq!(arabic(&roman(x, 0)), Some(f64::from(x)));
        }
        assert_eq!((based(255, 16, 4).as_str(), signed("FFFFFFFFFE", 16), signed("101", 2)), ("00FF", Ok(-2.0), Ok(5.0)));
        assert!((convert(10.0, "km", "mi").unwrap() - 6.21371192237334).abs() < 1e-12);
        assert!((convert(68.0, "F", "C").unwrap() - 20.0).abs() < 1e-12);
        assert!((convert(1.0, "cm^2", "m^2").unwrap() - 1e-4).abs() < 1e-18);
        assert_eq!(convert(1.0, "m", "sec"), Err(ErrorKind::NA));
    }

    #[test]
    fn money_and_days() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.005, "{a} for {b}");
        near(one("DB", &[1_000_000.0, 100_000.0, 6.0, 1.0, 7.0]), 186_083.33);
        near(one("DB", &[1_000_000.0, 100_000.0, 6.0, 7.0, 7.0]), 15_845.10);
        near(one("DDB", &[2400.0, 300.0, 10.0, 10.0]), 22.12);
        near(one("VDB", &[2400.0, 300.0, 3650.0, 0.0, 1.0]), 1.315);
        near(one("VDB", &[2400.0, 300.0, 10.0, 0.0, 1.0]), 480.0);
        near(one("SYD", &[30_000.0, 7500.0, 10.0, 1.0]), 4090.91);
        near(one("CUMIPMT", &[0.09 / 12.0, 360.0, 125_000.0, 13.0, 24.0, 0.0]), -11_135.23);
        near(one("CUMPRINC", &[0.09 / 12.0, 360.0, 125_000.0, 13.0, 24.0, 0.0]), -934.11);
        assert_eq!(one("EASTERSUNDAY", &[2026.0]), numfmt::serial_from_ymd(2026, 4, 5));
        assert_eq!(one("WEEKSINYEAR", &[numfmt::serial_from_ymd(2026, 6, 1)]), 53.0);
        assert_eq!(days_off(Some(&Value::Number(1.0))), Ok([false, false, false, false, false, true, true]));
        assert_eq!(days_off(Some(&Value::Number(2.0))), Ok([true, false, false, false, false, false, true]));
        assert_eq!(days_off(Some(&Value::Number(11.0))), Ok([false, false, false, false, false, false, true]));
    }
}
