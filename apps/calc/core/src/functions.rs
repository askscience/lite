//! The functions formulas call, by their English names.

use std::cmp::Ordering;
use std::rc::Rc;

use crate::engine::{clean, col_name, compare, parse_value, Criterion, ErrorKind, Expr, Key, Value, MAX_COLS, MAX_ROWS};
use crate::eval::{on_sheet, Arg, Eval, Grid, Look, EMPTY};
use crate::{more, numfmt};

type Out<T> = Result<T, ErrorKind>;

/// Every function there is, for the list the window proposes.
pub const FUNCTIONS: &[&str] = &[
    "ABS", "ACOS", "ACOSH", "ACOT", "ACOTH", "ADDRESS", "AGGREGATE", "ANCHORARRAY", "AND", "ARABIC", "AREAS", "ASC", "ASIN", "ASINH", "ATAN", "ATAN2", "ATANH", "AVEDEV", "AVERAGE", "AVERAGEA", "AVERAGEIF",
    "AVERAGEIFS", "B", "BASE", "BETA.DIST", "BETA.INV", "BETADIST", "BETAINV", "BIN2DEC", "BIN2HEX", "BIN2OCT", "BINOM.DIST", "BINOM.DIST.RANGE", "BINOM.INV", "BINOMDIST", "BITAND", "BITLSHIFT",
    "BITOR", "BITRSHIFT", "BITXOR", "CEILING", "CEILING.MATH", "CEILING.PRECISE", "CELL", "CHAR", "CHIDIST", "CHIINV", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST",
    "CHISQDIST", "CHISQINV", "CHITEST", "CHOOSE", "CHOOSECOLS", "CHOOSEROWS", "CLEAN", "CODE", "COLUMN", "COLUMNS", "COMBIN", "COMBINA", "CONCAT", "CONCATENATE", "CONFIDENCE", "CONFIDENCE.NORM",
    "CONFIDENCE.T", "CONVERT", "CORREL", "COS", "COSH", "COT", "COTH", "COUNT", "COUNTA", "COUNTBLANK", "COUNTIF", "COUNTIFS", "COVAR", "COVARIANCE.P", "COVARIANCE.S", "CRITBINOM", "CSC", "CSCH",
    "CUMIPMT", "CUMPRINC", "DATE", "DATEDIF", "DATEVALUE", "DAVERAGE", "DAY", "DAYS", "DAYS360", "DAYSINMONTH", "DAYSINYEAR", "DB", "DBCS", "DCOUNT", "DCOUNTA", "DDB", "DEC2BIN", "DEC2HEX", "DEC2OCT",
    "DECIMAL", "DEGREES", "DELTA", "DEVSQ", "DGET", "DISC", "DMAX", "DMIN", "DOLLAR", "DOLLARDE", "DOLLARFR", "DPRODUCT", "DROP", "DSTDEV", "DSTDEVP", "DSUM", "DVAR", "DVARP", "EASTERSUNDAY", "EDATE",
    "EFFECT", "ENCODEURL", "EOMONTH", "ERF", "ERF.PRECISE", "ERFC", "ERFC.PRECISE", "ERROR.TYPE", "ERRORTYPE", "EUROCONVERT", "EVEN", "EXACT", "EXP", "EXPON.DIST", "EXPONDIST", "F.DIST", "F.DIST.RT",
    "F.INV", "F.INV.RT", "F.TEST", "FACT", "FACTDOUBLE", "FALSE", "FDIST", "FILTER", "FIND", "FINV", "FISHER", "FISHERINV", "FIXED", "FLOOR", "FLOOR.MATH", "FLOOR.PRECISE", "FORECAST",
    "FORECAST.LINEAR", "FORMULATEXT", "FREQUENCY", "FTEST", "FV", "FVSCHEDULE", "GAMMA", "GAMMA.DIST", "GAMMA.INV", "GAMMADIST", "GAMMAINV", "GAMMALN", "GAMMALN.PRECISE", "GAUSS", "GCD", "GEOMEAN",
    "GESTEP", "GROWTH", "HARMEAN", "HEX2BIN", "HEX2DEC", "HEX2OCT", "HLOOKUP", "HOUR", "HSTACK", "HYPERLINK", "HYPGEOM.DIST", "HYPGEOMDIST", "IF", "IFERROR", "IFNA", "IFS", "INDEX", "INDIRECT", "INT",
    "INTERCEPT", "INTRATE", "IPMT", "IRR", "ISBLANK", "ISERR", "ISERROR", "ISEVEN", "ISFORMULA", "ISLEAPYEAR", "ISLOGICAL", "ISNA", "ISNONTEXT", "ISNUMBER", "ISO.CEILING", "ISODD", "ISOWEEKNUM",
    "ISPMT", "ISREF", "ISTEXT", "JIS", "KURT", "LARGE", "LCM", "LEFT", "LEFTB", "LEN", "LENB", "LINEST", "LN", "LOG", "LOG10", "LOGEST", "LOGINV", "LOGNORM.DIST", "LOGNORM.INV", "LOGNORMDIST",
    "LOOKUP", "LOWER", "MATCH", "MAX", "MAXA", "MAXIFS", "MDETERM", "MEDIAN", "MID", "MIDB", "MIN", "MINA", "MINIFS", "MINUTE", "MINVERSE", "MIRR", "MMULT", "MOD", "MODE", "MODE.MULT", "MODE.SNGL",
    "MONTH", "MONTHS", "MROUND", "MULTINOMIAL", "MUNIT", "N", "NA", "NEGBINOM.DIST", "NEGBINOMDIST", "NETWORKDAYS", "NETWORKDAYS.INTL", "NOMINAL", "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV",
    "NORMDIST", "NORMINV", "NORMSDIST", "NORMSINV", "NOT", "NOW", "NPER", "NPV", "NUMBERVALUE", "OCT2BIN", "OCT2DEC", "OCT2HEX", "ODD", "OFFSET", "OR", "PDURATION", "PEARSON", "PERCENTILE",
    "PERCENTILE.EXC", "PERCENTILE.INC", "PERCENTRANK", "PERCENTRANK.EXC", "PERCENTRANK.INC", "PERMUT", "PERMUTATIONA", "PHI", "PI", "PMT", "POISSON", "POISSON.DIST", "POWER", "PPMT", "PROB",
    "PRODUCT", "PROPER", "PV", "QUARTILE", "QUARTILE.EXC", "QUARTILE.INC", "QUOTIENT", "RADIANS", "RAND", "RANDARRAY", "RANDBETWEEN", "RANK", "RANK.AVG", "RANK.EQ", "RATE", "RECEIVED", "REPLACE",
    "REPT", "RIGHT", "RIGHTB", "ROMAN", "ROT13", "ROUND", "ROUNDDOWN", "ROUNDUP", "ROW", "ROWS", "RRI", "RSQ", "SEARCH", "SEC", "SECH", "SECOND", "SEQUENCE", "SERIESSUM", "SHEET", "SHEETS", "SIGN",
    "SIN", "SINH", "SKEW", "SKEW.P", "SLN", "SLOPE", "SMALL", "SORT", "SORTBY", "SQRT", "SQRTPI", "STANDARDIZE", "STDEV", "STDEV.P", "STDEV.S", "STDEVA", "STDEVP", "STDEVPA", "STEYX", "SUBSTITUTE",
    "SUBTOTAL", "SUM", "SUMIF", "SUMIFS", "SUMPRODUCT", "SUMSQ", "SUMX2MY2", "SUMX2PY2", "SUMXMY2", "SWITCH", "SYD", "T", "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TAKE",
    "TAN", "TANH", "TBILLEQ", "TBILLPRICE", "TBILLYIELD", "TDIST", "TEXT", "TEXTAFTER", "TEXTBEFORE", "TEXTJOIN", "TEXTSPLIT", "TIME", "TIMEVALUE", "TINV", "TOCOL", "TODAY", "TOROW", "TRANSPOSE",
    "TREND", "TRIM", "TRIMMEAN", "TRUE", "TRUNC", "TTEST", "TYPE", "UNICHAR", "UNICODE", "UNIQUE", "UPPER", "VALUE", "VAR", "VAR.P", "VAR.S", "VARA", "VARP", "VARPA", "VDB", "VLOOKUP", "VSTACK",
    "WEEKDAY", "WEEKNUM", "WEEKS", "WEEKSINYEAR", "WEIBULL", "WEIBULL.DIST", "WORKDAY", "WORKDAY.INTL", "WRAPCOLS", "WRAPROWS", "XIRR", "XLOOKUP", "XMATCH", "XNPV", "XOR", "YEAR", "YEARFRAC", "YEARS",
    "Z.TEST", "ZTEST",
];

pub fn knows(name: &str) -> bool {
    FUNCTIONS.binary_search(&name).is_ok()
}

const VALUE: ErrorKind = ErrorKind::Value;

/* ── values as numbers, dates, truths ───────────────────────── */

/// A value as a number for arithmetic: empty is 0, TRUE is 1, text that reads as a number
/// or a date counts, other text is `#VALUE!`.
pub fn num(v: &Value) -> Out<f64> {
    match v {
        Value::Empty => Ok(0.0),
        Value::Number(n) => Ok(*n),
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        Value::Text(s) => match parse_value(s) {
            Value::Number(n) => Ok(n),
            _ => numfmt::parse_date_text(s).ok_or(VALUE),
        },
        Value::Error(k) => Err(*k),
    }
}

/// A date: text that reads as one comes before text that reads as a number.
fn date(v: &Value) -> Out<f64> {
    let n = match v {
        Value::Text(s) => numfmt::parse_date_text(s).map_or_else(|| num(v), Ok)?,
        v => num(v)?,
    };
    if n < 0.0 { Err(ErrorKind::Num) } else { Ok(n) }
}

pub fn truth(v: &Value) -> Out<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Empty => Ok(false),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Text(s) => match s.to_uppercase().as_str() {
            "TRUE" | "VERO" => Ok(true),
            "FALSE" | "FALSO" => Ok(false),
            _ => Err(VALUE),
        },
        Value::Error(k) => Err(*k),
    }
}

fn text(v: &Value) -> Out<String> {
    if let Value::Error(k) = v { Err(*k) } else { Ok(v.to_text()) }
}

pub fn binary(op: &str, a: &Value, b: &Value) -> Out<Value> {
    if let Value::Error(k) = a {
        return Err(*k);
    }
    if let Value::Error(k) = b {
        return Err(*k);
    }
    Ok(match op {
        "&" => Value::Text(a.to_text() + &b.to_text()),
        "=" | "<>" | "<" | ">" | "<=" | ">=" => {
            let o = compare(a, b);
            Value::Bool(match op {
                "=" => o == Ordering::Equal,
                "<>" => o != Ordering::Equal,
                "<" => o == Ordering::Less,
                ">" => o == Ordering::Greater,
                "<=" => o != Ordering::Greater,
                _ => o != Ordering::Less,
            })
        }
        _ => {
            let (x, y) = (num(a)?, num(b)?);
            let r = match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" if y == 0.0 => return Err(ErrorKind::Div0),
                "/" => x / y,
                _ => x.powf(y),
            };
            finite(r)?
        }
    })
}

fn finite(n: f64) -> Out<Value> {
    if n.is_finite() { Ok(Value::Number(n)) } else { Err(ErrorKind::Num) }
}

/// The numbers aggregate functions take: from cells only numbers (text, truths and empty
/// ones are passed over, an error stops); what is written into the call must be one.
fn numbers(args: &[Arg]) -> Out<Vec<f64>> {
    let mut out = Vec::new();
    for a in args {
        match a {
            Arg::Missing => out.push(0.0),
            Arg::Val(Value::Empty) => {}
            Arg::Val(v) => out.push(num(v)?),
            Arg::Cell(v, _) => match v {
                Value::Number(n) => out.push(*n),
                Value::Error(k) => return Err(*k),
                _ => {}
            },
            Arg::Range(g) => {
                for v in g.iter() {
                    match v {
                        Value::Number(n) => out.push(*n),
                        Value::Error(k) => return Err(*k),
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(out)
}

/// As [`numbers`], with text in cells as 0 and truths as 1 (`AVERAGEA`, `MAXA`).
pub(crate) fn all_numbers(args: &[Arg]) -> Out<Vec<f64>> {
    let mut out = Vec::new();
    let mut bad = None;
    for a in args {
        if let Arg::Val(v @ Value::Text(_)) = a {
            out.push(num(v)?);
            continue;
        }
        a.each(&mut |v| match v {
            Value::Empty => {}
            Value::Text(_) => out.push(0.0),
            Value::Error(k) => bad = bad.or(Some(*k)),
            v => out.extend(num(v).ok()),
        });
    }
    bad.map_or(Ok(out), Err)
}

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// The sum of the squares of what each is off the mean.
fn spread(v: &[f64]) -> f64 {
    let m = mean(v);
    v.iter().map(|x| (x - m) * (x - m)).sum()
}

pub(crate) fn aggregate(name: &str, v: Vec<f64>) -> Out<f64> {
    let n = v.len();
    Ok(match name {
        "SUM" => v.iter().sum(),
        "COUNT" => n as f64,
        "SUMSQ" => v.iter().map(|x| x * x).sum(),
        "PRODUCT" if n == 0 => 0.0,
        "PRODUCT" => v.iter().product(),
        "MIN" | "MAX" if n == 0 => 0.0,
        "MIN" => v.iter().copied().fold(f64::INFINITY, f64::min),
        "MAX" => v.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "AVERAGE" if n == 0 => return Err(ErrorKind::Div0),
        "AVERAGE" => mean(&v),
        "STDEV" | "STDEV.S" | "VAR" | "VAR.S" if n < 2 => return Err(ErrorKind::Div0),
        "STDEVP" | "STDEV.P" | "VARP" | "VAR.P" if n == 0 => return Err(ErrorKind::Div0),
        "STDEV" | "STDEV.S" => (spread(&v) / (n - 1) as f64).sqrt(),
        "STDEVP" | "STDEV.P" => (spread(&v) / n as f64).sqrt(),
        "VAR" | "VAR.S" => spread(&v) / (n - 1) as f64,
        "VARP" | "VAR.P" => spread(&v) / n as f64,
        _ if n == 0 => return Err(ErrorKind::Num),
        "MEDIAN" => percentile(&sorted(v), 0.5),
        "DEVSQ" => spread(&v),
        "AVEDEV" => {
            let m = mean(&v);
            v.iter().map(|x| (x - m).abs()).sum::<f64>() / n as f64
        }
        "GEOMEAN" | "HARMEAN" if v.iter().any(|x| *x <= 0.0) => return Err(ErrorKind::Num),
        "GEOMEAN" => (v.iter().map(|x| x.ln()).sum::<f64>() / n as f64).exp(),
        "HARMEAN" => n as f64 / v.iter().map(|x| 1.0 / x).sum::<f64>(),
        "MODE" | "MODE.SNGL" => {
            // The first of those that come most often.
            let s = sorted(v.clone());
            let count = |x: f64| s.partition_point(|y| *y <= x) - s.partition_point(|y| *y < x);
            let most = v.iter().map(|x| count(*x)).max().unwrap_or(0);
            if most < 2 {
                return Err(ErrorKind::NA);
            }
            v.iter().copied().find(|x| count(*x) == most).unwrap_or(0.0)
        }
        _ => return Err(ErrorKind::Name),
    })
}

/// Of a sorted list, between two of it where none falls on the place.
pub(crate) fn percentile(v: &[f64], k: f64) -> f64 {
    let at = k * (v.len() - 1) as f64;
    let (lo, hi) = (at.floor() as usize, at.ceil() as usize);
    v[lo] + (v[hi.min(v.len() - 1)] - v[lo]) * (at - lo as f64)
}

/// Pairs of numbers from two lists of the same shape.
pub(crate) fn both(a: &Arg, b: &Arg) -> Out<Vec<(f64, f64)>> {
    let (a, b) = (a.grid(), b.grid());
    if a.size() != b.size() {
        return Err(ErrorKind::NA);
    }
    let mut out = Vec::new();
    for i in 0..a.used.0.max(b.used.0).max(a.used.1).max(b.used.1).max(1) * a.cols.min(b.cols).max(1) {
        let of = |g: &Grid| g.get(i / g.cols, i % g.cols).cloned().unwrap_or(Value::Empty);
        match (of(&a), of(&b)) {
            (Value::Error(k), _) | (_, Value::Error(k)) => return Err(k),
            (Value::Number(x), Value::Number(y)) => out.push((x, y)),
            _ => {}
        }
    }
    Ok(out)
}

/// The slope and the start of the line nearest to the points `(x, y)`.
fn line(p: &[(f64, f64)]) -> Out<(f64, f64)> {
    if p.is_empty() {
        return Err(ErrorKind::Div0);
    }
    let n = p.len() as f64;
    let (mx, my) = (p.iter().map(|q| q.0).sum::<f64>() / n, p.iter().map(|q| q.1).sum::<f64>() / n);
    let xx: f64 = p.iter().map(|q| (q.0 - mx) * (q.0 - mx)).sum();
    if xx == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let m = p.iter().map(|q| (q.0 - mx) * (q.1 - my)).sum::<f64>() / xx;
    Ok((m, my - m * mx))
}

pub(crate) fn correl(p: &[(f64, f64)]) -> Out<f64> {
    let n = p.len() as f64;
    let (mx, my) = (p.iter().map(|q| q.0).sum::<f64>() / n, p.iter().map(|q| q.1).sum::<f64>() / n);
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for (x, y) in p {
        xx += (x - mx) * (x - mx);
        yy += (y - my) * (y - my);
        xy += (x - mx) * (y - my);
    }
    if xx == 0.0 || yy == 0.0 || p.is_empty() { Err(ErrorKind::Div0) } else { Ok(xy / (xx * yy).sqrt()) }
}

/* ── the call ───────────────────────────────────────────────── */

/// Functions of single values: given a list they work on every place of it.
fn single(name: &str) -> bool {
    matches!(
        name,
        "ABS" | "ACOS" | "ASIN" | "ATAN" | "ATAN2" | "CEILING" | "CEILING.MATH" | "CHAR" | "CLEAN" | "CODE" | "COMBIN" | "COS" | "COSH" | "DATE" | "DATEDIF" | "DATEVALUE" | "DAY" | "DAYS" | "DAYS360"
            | "DEGREES" | "EDATE" | "EOMONTH" | "EVEN" | "EXACT" | "EXP" | "FACT" | "FIND" | "FIXED" | "FLOOR" | "FLOOR.MATH" | "HOUR" | "INT" | "ISBLANK" | "ISERR" | "ISERROR" | "ISEVEN" | "ISLOGICAL"
            | "ISNA" | "ISNONTEXT" | "ISNUMBER" | "ISODD" | "ISOWEEKNUM" | "ISTEXT" | "LEFT" | "LEN" | "LN" | "LOG" | "LOG10" | "LOWER" | "MID" | "MINUTE" | "MOD" | "MONTH" | "MROUND" | "NOT" | "ODD"
            | "PERMUT" | "POWER" | "PROPER" | "QUOTIENT" | "RADIANS" | "REPLACE" | "REPT" | "RIGHT" | "ROUND" | "ROUNDDOWN" | "ROUNDUP" | "SEARCH" | "SECOND" | "SIGN" | "SIN" | "SINH" | "SQRT"
            | "SUBSTITUTE" | "TAN" | "TANH" | "TEXT" | "TIME" | "TIMEVALUE" | "TRIM" | "TRUNC" | "UNICHAR" | "UNICODE" | "UPPER" | "VALUE" | "WEEKDAY" | "WEEKNUM" | "YEAR" | "YEARFRAC"
    ) || more::takes(name).is_some()
}

/// Whether argument `i` of a function is one value, where a list says several.
pub(crate) fn takes_one(name: &str, i: usize) -> bool {
    match name {
        "IF" | "CHOOSE" | "LOOKUP" | "NPV" | "FORECAST" | "FORECAST.LINEAR" | "SUBTOTAL" | "HYPERLINK" => i == 0,
        "IFS" => i % 2 == 0,
        "SWITCH" => i == 0 || i % 2 == 1,
        "OFFSET" | "INDEX" => i > 0,
        "COUNTIF" | "SUMIF" | "AVERAGEIF" | "LARGE" | "SMALL" | "PERCENTILE" | "PERCENTILE.INC" | "QUARTILE" | "QUARTILE.INC" | "IRR" => i == 1,
        "COUNTIFS" => i % 2 == 1,
        "SUMIFS" | "AVERAGEIFS" | "MINIFS" | "MAXIFS" => i > 0 && i % 2 == 0,
        "VLOOKUP" | "HLOOKUP" | "XMATCH" => i != 1,
        "MATCH" | "RANK" | "RANK.EQ" | "RANK.AVG" => i == 0 || i == 2,
        "XLOOKUP" => i == 0 || i > 2,
        "TEXTJOIN" | "NETWORKDAYS" | "WORKDAY" | "AGGREGATE" => i < 2,
        "IFERROR" | "IFNA" | "INDIRECT" | "CONCATENATE" | "ADDRESS" | "RANDBETWEEN" | "PMT" | "IPMT" | "PPMT" | "FV" | "PV" | "NPER" | "RATE" | "SLN" => true,
        n => single(n),
    }
}

/// Whether argument `i` is worked out as a list, whatever kind of formula it is in.
pub(crate) fn takes_list(name: &str, i: usize, ods: bool) -> bool {
    match name {
        "SUMPRODUCT" | "CORREL" | "SLOPE" | "INTERCEPT" | "RSQ" => true,
        "LOOKUP" | "FORECAST" | "FORECAST.LINEAR" => i > 0,
        "XLOOKUP" => i == 1 || i == 2,
        "XMATCH" => i == 1,
        "AGGREGATE" => i > 1,
        "INDEX" => i == 0 && !ods,
        "MATCH" | "VLOOKUP" | "HLOOKUP" => i == 1 && ods,
        n => more::takes_list(n),
    }
}

/// Whether it stands for several cells, or for as many as those in it.
pub(crate) fn several(e: &Expr) -> bool {
    let Expr::Call(name, args) = e else { return matches!(e, Expr::Range(..) | Expr::Span(..) | Expr::Shared(..)) };
    let small = |e: &Expr| matches!(e, Expr::Num(1.0) | Expr::Missing);
    match name.as_str() {
        "ANCHORARRAY" => true,
        "ROW" | "COLUMN" => args.first().is_some_and(several),
        "IF" | "CHOOSE" => args.iter().skip(1).any(several),
        "IFERROR" | "IFNA" => args.iter().any(several),
        "INDEX" => args.iter().skip(1).any(|a| matches!(a, Expr::Num(0.0) | Expr::Missing)),
        "OFFSET" if args.len() > 3 => !args[3..].iter().all(small),
        "OFFSET" => args.first().is_some_and(several),
        "INDIRECT" => matches!(args.first(), Some(Expr::Str(s)) if s.contains(':')),
        _ => false,
    }
}

/// How many arguments a function of single values takes.
fn takes(name: &str) -> (usize, usize) {
    match name {
        "DATE" | "DATEDIF" | "MID" | "TIME" => (3, 3),
        "REPLACE" => (4, 4),
        "SUBSTITUTE" => (3, 4),
        "ATAN2" | "COMBIN" | "DAYS" | "EDATE" | "EOMONTH" | "EXACT" | "MOD" | "MROUND" | "PERMUT" | "POWER" | "QUOTIENT" | "REPT" | "TEXT" => (2, 2),
        "DAYS360" | "FIND" | "SEARCH" | "YEARFRAC" => (2, 3),
        "FIXED" | "CEILING.MATH" | "FLOOR.MATH" => (1, 3),
        "CEILING" | "FLOOR" | "ISOWEEKNUM" | "LEFT" | "LOG" | "RIGHT" | "ROUND" | "ROUNDDOWN" | "ROUNDUP" | "TRUNC" | "WEEKDAY" | "WEEKNUM" => (1, 2),
        n => more::takes(n).unwrap_or((1, 1)),
    }
}

/// Whether argument `i` of a function that is no function of single values may be a list,
/// and the function then has one answer for each of it.
fn spread_over(name: &str, i: usize) -> bool {
    match name {
        "IF" | "IFERROR" | "IFNA" | "COUNTIF" | "SUMIF" | "AVERAGEIF" | "SUBTOTAL" | "AGGREGATE" | "HYPERLINK" | "OFFSET" | "LOOKUP" => name == "LOOKUP" && i == 0,
        "IFS" | "SWITCH" | "CHOOSE" => true,
        "NPV" => false,
        n => !single(n) && takes_one(n, i),
    }
}

/// Whether what it comes to may be several values.
fn listed(e: &Expr) -> bool {
    match e {
        Expr::Range(a, b) => a != b,
        Expr::Span(..) | Expr::Shared(..) => true,
        Expr::List(rows, cols, _) => rows * cols > 1,
        Expr::Neg(x) | Expr::Percent(x) => listed(x),
        Expr::Bin(_, a, b) => listed(a) || listed(b),
        Expr::Call(name, args) => match name.as_str() {
            "ROW" | "COLUMN" | "OFFSET" | "TRANSPOSE" | "FREQUENCY" | "MMULT" => args.first().is_some_and(listed),
            "INDEX" => several(e) || args.iter().skip(1).any(listed),
            "IF" | "IFERROR" | "IFNA" | "IFS" | "SWITCH" | "CHOOSE" => args.iter().any(listed),
            "INDIRECT" => several(e) || args.iter().any(listed),
            "COUNTIF" | "SUMIF" | "AVERAGEIF" => args.get(1).is_some_and(listed),
            n if more::answers_list(n) => true,
            n if single(n) => args.iter().any(listed),
            n => args.iter().enumerate().any(|(i, a)| spread_over(n, i) && listed(a)),
        },
        _ => false,
    }
}

/// The answers for each of the lists among the arguments that are asked one value; `None`
/// when there is no list after all.
fn each_of<'s>(ev: &Eval<'s>, name: &str, raw: &[Expr]) -> Out<Option<Arg<'s>>> {
    let lists: Vec<Option<Arg>> = raw.iter().enumerate().map(|(i, e)| (spread_over(name, i) && listed(e)).then(|| ev.eval(e))).collect();
    if !lists.iter().enumerate().any(|(i, a)| takes_one(name, i) && a.as_ref().is_some_and(|a| a.several().is_some())) {
        return Ok(None);
    }
    // What does not change is worked out once.
    let fixed = |e: &Expr| match e {
        Expr::Call(..) | Expr::Bin(..) | Expr::Neg(_) | Expr::Percent(_) if !matches!(name, "IFS" | "SWITCH" | "CHOOSE") => match ev.eval(e) {
            Arg::Missing => Expr::Missing,
            Arg::Cell(_, k) => Expr::Ref(k),
            Arg::Val(v) => Expr::List(1, 1, vec![v]),
            Arg::Range(g) => match g.from {
                Some((a, b)) => Expr::Range(a, b),
                None => Expr::List(g.used.0, g.used.1, g.iter().cloned().collect()),
            },
        },
        e => e.clone(),
    };
    let args: Vec<Expr> = raw.iter().zip(&lists).map(|(e, l)| if l.is_some() { Expr::Missing } else { fixed(e) }).collect();
    placed_each(&args, lists, |a| call(ev, name, a).unwrap_or_else(|k| Value::Error(k).into()).one().clone())
}

/// `f` of the arguments with each place of the lists in turn.
fn placed_each<'s>(args: &[Expr], lists: Vec<Option<Arg<'s>>>, f: impl Fn(&[Expr]) -> Value) -> Out<Option<Arg<'s>>> {
    let several: Vec<&Rc<Grid>> = lists.iter().flatten().filter_map(Arg::several).collect();
    if several.is_empty() {
        return Ok(None);
    }
    let rows = several.iter().map(|g| if g.rows == 1 { 1 } else { g.used.0.max(1) }).max().unwrap_or(1);
    let cols = several.iter().map(|g| if g.cols == 1 { 1 } else { g.used.1.max(1) }).max().unwrap_or(1);
    if rows * cols > 200_000 {
        return Err(ErrorKind::Num);
    }
    let mut args = args.to_vec();
    let mut out = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            for (a, l) in args.iter_mut().zip(&lists) {
                let Some(l) = l else { continue };
                let v = match l.several() {
                    Some(g) => g.get(if g.rows == 1 { 0 } else { r }, if g.cols == 1 { 0 } else { c }).cloned().unwrap_or(Value::Error(ErrorKind::NA)),
                    None => l.one().clone(),
                };
                *a = Expr::List(1, 1, vec![v]);
            }
            out.push(f(&args));
        }
    }
    Ok(Some(Arg::Range(Rc::new(Grid::own(rows, cols, out)))))
}

pub(crate) fn call<'s>(ev: &Eval<'s>, name: &str, raw: &[Expr]) -> Out<Arg<'s>> {
    let has = |a: usize, b: usize| if (a..=b).contains(&raw.len()) { Ok(()) } else { Err(VALUE) };
    let one = |i: usize| ev.eval(&raw[i]);
    if single(name) {
        let (a, b) = takes(name);
        has(a, b)?;
        let args: Vec<Arg> = raw.iter().map(|a| ev.eval(a)).collect();
        return Ok(ev.over(&args, |v| of_one(name, v)));
    }
    if raw.iter().enumerate().any(|(i, e)| spread_over(name, i) && takes_one(name, i) && listed(e)) {
        if let Some(out) = each_of(ev, name, raw)? {
            return Ok(out);
        }
    }
    if name == "SUBTOTAL" && raw.len() == 2 {
        // `SUBTOTAL(3,OFFSET(A1,ROW(1:9),0))`: one for each of the places.
        if let Expr::Call(inner, args) = &raw[1] {
            if matches!(inner.as_str(), "OFFSET" | "INDIRECT") && args.iter().enumerate().any(|(i, e)| takes_one(inner, i) && listed(e)) {
                let lists: Vec<Option<Arg>> = args.iter().enumerate().map(|(i, e)| (takes_one(inner, i) && listed(e)).then(|| ev.eval(e))).collect();
                if let Some(out) = placed_each(args, lists, |a| ev.eval(&Expr::Call(name.into(), vec![raw[0].clone(), Expr::Call(inner.clone(), a.to_vec())])).one().clone())? {
                    return Ok(out);
                }
            }
        }
    }
    // Those that look only at what they take, or at where it is.
    match name {
        "IF" => {
            has(1, 3)?;
            let cond = one(0);
            if raw.len() == 1 {
                return Ok(ev.over(&[cond], |v| truth(v[0]).map(Value::Bool)));
            }
            if cond.several().is_some() {
                let args = [cond, one(1), if raw.len() > 2 { one(2) } else { Value::Bool(false).into() }];
                return Ok(ev.over(&args, |v| Ok(if truth(v[0])? { v[1].clone() } else { v[2].clone() })));
            }
            return Ok(match (truth(cond.one())?, raw.len()) {
                (true, _) => one(1),
                (false, 3) => one(2),
                _ => Value::Bool(false).into(),
            });
        }
        "IFS" => {
            if raw.is_empty() || raw.len() % 2 != 0 {
                return Err(VALUE);
            }
            for i in (0..raw.len()).step_by(2) {
                if truth(one(i).one())? {
                    return Ok(one(i + 1));
                }
            }
            return Err(ErrorKind::NA);
        }
        "SWITCH" => {
            if raw.len() < 3 {
                return Err(VALUE);
            }
            let v = one(0);
            if let Value::Error(k) = v.one() {
                return Err(*k);
            }
            for p in raw[1..].chunks(2) {
                match p {
                    [last] => return Ok(ev.eval(last)),
                    [k, r] if compare(v.one(), ev.eval(k).one()) == Ordering::Equal => return Ok(ev.eval(r)),
                    _ => {}
                }
            }
            return Err(ErrorKind::NA);
        }
        "IFERROR" | "IFNA" => {
            has(2, 2)?;
            let v = one(0);
            let falls = |v: &Value| matches!(v, Value::Error(k) if name == "IFERROR" || *k == ErrorKind::NA);
            if v.several().is_some() {
                return Ok(ev.over(&[v, one(1)], |v| Ok(if falls(v[0]) { v[1].clone() } else { v[0].clone() })));
            }
            return Ok(if falls(v.one()) { one(1) } else { v });
        }
        "CHOOSE" => {
            if raw.len() < 2 {
                return Err(VALUE);
            }
            let n = num(one(0).one())?;
            return if n >= 1.0 && (n as usize) < raw.len() { Ok(one(n as usize)) } else { Err(VALUE) };
        }
        "ROW" | "COLUMN" => {
            has(0, 1)?;
            let at = match raw.first() {
                Some(e) => ev.place(e).ok_or(VALUE)?,
                None => (ev.at.get(), ev.at.get()),
            };
            let (from, to) = if name == "ROW" { (at.0.row, at.1.row) } else { (at.0.col + 1, at.1.col + 1) };
            if from == to || ev.deep.get() < 2 {
                return Ok(Value::Number(from as f64).into());
            }
            let v: Vec<Value> = (from..=to.min(from + 100_000)).map(|n| Value::Number(n as f64)).collect();
            let n = v.len();
            return Ok(Arg::Range(Rc::new(if name == "ROW" { Grid::own(n, 1, v) } else { Grid::own(1, n, v) })));
        }
        "ROWS" | "COLUMNS" => {
            has(1, 1)?;
            let (rows, cols) = match ev.place(&raw[0]) {
                Some((a, b)) => ((b.row - a.row + 1) as usize, (b.col - a.col + 1) as usize),
                None => {
                    let g = one(0).grid();
                    (g.rows, g.cols)
                }
            };
            return Ok(Value::Number(if name == "ROWS" { rows } else { cols } as f64).into());
        }
        "ANCHORARRAY" => {
            has(1, 1)?;
            let (a, _) = ev.place(&raw[0]).ok_or(ErrorKind::Ref)?;
            return Ok(cells(ev, a, ev.end(a).ok_or(ErrorKind::Ref)?));
        }
        "OFFSET" => {
            has(3, 5)?;
            let (a, b) = ev.place(&raw[0]).ok_or(VALUE)?;
            let n = |i: usize, or: f64| match raw.get(i).map(|e| ev.eval(e)) {
                None | Some(Arg::Missing) => Ok(or),
                Some(v) => num(v.one()).map(f64::trunc),
            };
            let (dr, dc) = (n(1, 0.0)? as i64, n(2, 0.0)? as i64);
            let (h, w) = (n(3, (b.row - a.row + 1) as f64)? as i64, n(4, (b.col - a.col + 1) as f64)? as i64);
            if h == 0 || w == 0 {
                return Err(ErrorKind::Ref);
            }
            // A size below zero goes up or to the left.
            let (r, c) = (a.row as i64 + dr + if h < 0 { h + 1 } else { 0 }, a.col as i64 + dc + if w < 0 { w + 1 } else { 0 });
            let (r2, c2) = (r + h.abs() - 1, c + w.abs() - 1);
            if !on_sheet(r, c) || !on_sheet(r2, c2) {
                return Err(ErrorKind::Ref);
            }
            return Ok(cells(ev, Key { sheet: a.sheet, row: r as u32, col: c as u32 }, Key { sheet: a.sheet, row: r2 as u32, col: c2 as u32 }));
        }
        "INDIRECT" => {
            has(1, 2)?;
            let to = text(one(0).one())?;
            let by_number = raw.len() == 2 && !matches!(one(1), Arg::Missing) && !truth(one(1).one())?;
            let (a, b) = if by_number { numbered_ref(ev, &to) } else { ev.read(&to).or_else(|| ev.read(&dotted(&to)?)) }.ok_or(ErrorKind::Ref)?;
            return Ok(cells(ev, a, b));
        }
        "INDEX" => return index(ev, raw),
        "SUMIF" | "AVERAGEIF" | "COUNTIF" => return conditional(ev, name, raw),
        "SUBTOTAL" | "AGGREGATE" => return subtotal(ev, name, raw),
        "HYPERLINK" => {
            has(1, 2)?;
            return Ok(one(raw.len() - 1));
        }
        "ISFORMULA" => {
            has(1, 1)?;
            let (a, _) = ev.place(&raw[0]).ok_or(VALUE)?;
            return Ok(Value::Bool(ev.formula(a).is_some()).into());
        }
        _ => {}
    }
    if let Some(out) = more::call(ev, name, raw)? {
        return Ok(out);
    }
    let args: Vec<Arg> = raw.iter().map(|a| ev.eval(a)).collect();
    of_lists(ev, name, &args).map(Arg::Val)
}

/// `Sheet.A1:B2` and `$'My sheet'.A1`, as LibreOffice writes them: with `!` for the point.
fn dotted(text: &str) -> Option<String> {
    let t = text.trim().trim_start_matches('$');
    let first = t.split_once(':').map_or(t, |p| p.0);
    let at = first.rfind('.').filter(|i| *i > 0)?;
    let second = t[at + 1..].split_once(':').map_or(String::new(), |(_, b)| format!(":{}", b.rsplit_once('.').map_or(b, |p| p.1)));
    let sheet = t[..at].trim_matches('\'').replace("''", "'");
    Some(format!("{}!{}{second}", crate::engine::quote_sheet(&sheet), &first[at + 1..]))
}

/// `R3C15`, `R[-1]C`, `Data!R1C1:R9C2`, `C[2]`.
fn numbered_ref(ev: &Eval, text: &str) -> Option<(Key, Key)> {
    let at = ev.at.get();
    let (sheet, body) = match text.trim().rsplit_once('!') {
        Some((s, b)) => (ev.sheet(&s.trim_matches('\'').replace("''", "'"))?, b),
        None => (at.sheet, text.trim()),
    };
    // The number after `R` or `C`, from where the formula is when in brackets; the rest.
    fn part(s: &str, letter: char, own: i64) -> Option<(i64, &str)> {
        let s = s.strip_prefix([letter, letter.to_ascii_lowercase()])?;
        if let Some((n, rest)) = s.strip_prefix('[').and_then(|s| s.split_once(']')) {
            return Some((own + n.trim().parse::<i64>().ok()?, rest));
        }
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        Some((if n == 0 { own } else { s[..n].parse().ok()? }, &s[n..]))
    }
    let one = |s: &str| -> Option<(Key, Key)> {
        let row = part(s, 'R', at.row as i64);
        let (rest, whole) = row.map_or((s, true), |r| (r.1, false));
        let col = part(rest, 'C', at.col as i64 + 1);
        if (whole && col.is_none()) || !col.map_or(rest, |c| c.1).is_empty() {
            return None;
        }
        let key = |r: i64, c: i64| on_sheet(r, c - 1).then(|| Key { sheet, row: r as u32, col: (c - 1) as u32 });
        let (r, c) = (row.map(|r| r.0), col.map(|c| c.0));
        Some((key(r.unwrap_or(1), c.unwrap_or(1))?, key(r.unwrap_or(MAX_ROWS as i64), c.unwrap_or(MAX_COLS as i64))?))
    };
    match body.split_once(':') {
        Some((a, b)) => Some((one(a)?.0, one(b)?.1)),
        None => one(body),
    }
}

fn cells<'s>(ev: &Eval<'s>, a: Key, b: Key) -> Arg<'s> {
    if a == b { Arg::Cell(ev.cell(a), a) } else { ev.range(a, b) }
}

/* ── of single values ───────────────────────────────────────── */

pub(crate) fn round(x: f64, digits: f64, how: &str) -> f64 {
    let f = 10f64.powf(digits.abs());
    let scaled = clean(if digits < 0.0 { x / f } else { x * f });
    let r = match how {
        "ROUND" => scaled.abs().round(),
        "ROUNDUP" => scaled.abs().ceil(),
        _ => scaled.abs().floor(),
    }
    .copysign(scaled);
    if digits < 0.0 { r * f } else { r / f }
}

/// To a multiple of `step`; `up`: away from below.
fn multiple(x: f64, step: f64, up: bool) -> f64 {
    if step == 0.0 {
        return 0.0;
    }
    let q = clean(x / step);
    (if up { q.ceil() } else { q.floor() }) * step
}

fn of_one(name: &str, v: &[&Value]) -> Out<Value> {
    // What asks about errors takes them.
    if name.starts_with("IS") && !matches!(name, "ISEVEN" | "ISODD" | "ISOWEEKNUM" | "ISO.CEILING" | "ISLEAPYEAR") {
        let v = v[0];
        return Ok(Value::Bool(match name {
            "ISBLANK" => *v == Value::Empty,
            "ISNUMBER" => matches!(v, Value::Number(_)),
            "ISTEXT" => matches!(v, Value::Text(_)),
            "ISNONTEXT" => !matches!(v, Value::Text(_)),
            "ISLOGICAL" => matches!(v, Value::Bool(_)),
            "ISERROR" => matches!(v, Value::Error(_)),
            "ISERR" => matches!(v, Value::Error(k) if *k != ErrorKind::NA),
            _ => matches!(v, Value::Error(ErrorKind::NA)),
        }));
    }
    let n = |i: usize| num(v[i]);
    let or = |i: usize, d: f64| v.get(i).map_or(Ok(d), |v| if **v == Value::Empty { Ok(d) } else { num(v) });
    let s = |i: usize| text(v[i]);
    let d = |i: usize| date(v[i]);
    let word = |s: String| Ok(Value::Text(s));
    let r = match name {
        "ABS" => n(0)?.abs(),
        "SIGN" => {
            let x = n(0)?;
            if x == 0.0 { 0.0 } else { x.signum() }
        }
        "INT" => clean(n(0)?).floor(),
        "TRUNC" => round(n(0)?, or(1, 0.0)?.trunc(), "ROUNDDOWN"),
        "ROUND" | "ROUNDUP" | "ROUNDDOWN" => round(n(0)?, or(1, 0.0)?.trunc(), name),
        "MROUND" => {
            let (x, m) = (n(0)?, n(1)?);
            if x * m < 0.0 {
                return Err(ErrorKind::Num);
            }
            if m == 0.0 { 0.0 } else { clean(x / m).round() * m }
        }
        "CEILING" | "FLOOR" => {
            // An empty cell is 0 there.
            let (x, m) = (n(0)?, v.get(1).map_or(Ok(1.0), |v| num(v))?);
            if x > 0.0 && m < 0.0 {
                return Err(ErrorKind::Num);
            }
            if name == "FLOOR" && m == 0.0 && x != 0.0 {
                return Err(ErrorKind::Div0);
            }
            multiple(x, m, name == "CEILING")
        }
        "CEILING.MATH" | "FLOOR.MATH" => {
            let (x, m, mode) = (n(0)?, or(1, 1.0)?.abs(), or(2, 0.0)?);
            multiple(x, m, (name == "CEILING.MATH") != (x < 0.0 && mode != 0.0))
        }
        "EVEN" | "ODD" => {
            let x = n(0)?;
            let odd = f64::from(u8::from(name == "ODD"));
            let up = ((x.abs() - odd) / 2.0).ceil().max(0.0) * 2.0 + odd;
            if x < 0.0 { -up } else { up }
        }
        "ISEVEN" => return Ok(Value::Bool(n(0)?.trunc() % 2.0 == 0.0)),
        "ISODD" => return Ok(Value::Bool(n(0)?.trunc() % 2.0 != 0.0)),
        "SQRT" if n(0)? < 0.0 => return Err(ErrorKind::Num),
        "SQRT" => n(0)?.sqrt(),
        "POWER" => return binary("^", v[0], v[1]),
        "MOD" => {
            let (x, y) = (n(0)?, n(1)?);
            if y == 0.0 {
                return Err(ErrorKind::Div0);
            }
            // The sign follows the divisor, as in spreadsheets.
            x - y * (x / y).floor()
        }
        "QUOTIENT" => {
            if n(1)? == 0.0 {
                return Err(ErrorKind::Div0);
            }
            (n(0)? / n(1)?).trunc()
        }
        "EXP" => n(0)?.exp(),
        "LN" | "LOG10" | "LOG" => {
            let (x, base) = (n(0)?, or(1, 10.0)?);
            if x <= 0.0 || base <= 0.0 {
                return Err(ErrorKind::Num);
            }
            match name {
                "LN" => x.ln(),
                _ if base == 10.0 => x.log10(),
                _ if base == 1.0 => return Err(ErrorKind::Div0),
                _ => x.ln() / base.ln(),
            }
        }
        "SIN" => n(0)?.sin(),
        "COS" => n(0)?.cos(),
        "TAN" => n(0)?.tan(),
        "ASIN" => n(0)?.asin(),
        "ACOS" => n(0)?.acos(),
        "ATAN" => n(0)?.atan(),
        "ATAN2" => {
            // The place across comes first.
            let (x, y) = (n(0)?, n(1)?);
            if x == 0.0 && y == 0.0 {
                return Err(ErrorKind::Div0);
            }
            y.atan2(x)
        }
        "SINH" => n(0)?.sinh(),
        "COSH" => n(0)?.cosh(),
        "TANH" => n(0)?.tanh(),
        "DEGREES" => n(0)?.to_degrees(),
        "RADIANS" => n(0)?.to_radians(),
        "FACT" => {
            let x = n(0)?.trunc();
            if !(0.0..=170.0).contains(&x) {
                return Err(ErrorKind::Num);
            }
            (1..=x as u64).map(|k| k as f64).product()
        }
        "COMBIN" | "PERMUT" => {
            let (a, k) = (n(0)?.trunc(), n(1)?.trunc());
            if a < 0.0 || k < 0.0 || k > a {
                return Err(ErrorKind::Num);
            }
            let k = if name == "COMBIN" { k.min(a - k) } else { k };
            if k > 10_000.0 {
                return Err(ErrorKind::Num);
            }
            let r = (0..k as u64).fold(1.0, |r, i| r * (a - i as f64) / if name == "COMBIN" { (i + 1) as f64 } else { 1.0 });
            if name == "COMBIN" { r.round() } else { r }
        }
        "DATE" => {
            // Two-digit years read as 1900 + y, as in Excel.
            let y = n(0)?.trunc() as i64;
            let y = if (0..1900).contains(&y) { y + 1900 } else { y };
            let s = numfmt::serial_from_ymd(y, n(1)?.trunc() as i64, n(2)?.trunc() as i64);
            if s < 0.0 {
                return Err(ErrorKind::Num);
            }
            s
        }
        "TIME" => {
            let t = n(0)?.trunc() * 3600.0 + n(1)?.trunc() * 60.0 + n(2)?.trunc();
            if t < 0.0 {
                return Err(ErrorKind::Num);
            }
            (t / 86_400.0).fract()
        }
        "DATEVALUE" | "TIMEVALUE" => match v[0] {
            Value::Text(s) => {
                let t = numfmt::parse_date_text(s).ok_or(VALUE)?;
                if name == "DATEVALUE" { t.floor() } else { t.fract() }
            }
            Value::Error(k) => return Err(*k),
            _ => return Err(VALUE),
        },
        "YEAR" => numfmt::ymd_from_serial(d(0)?).0 as f64,
        "MONTH" => numfmt::ymd_from_serial(d(0)?).1 as f64,
        "DAY" => numfmt::ymd_from_serial(d(0)?).2 as f64,
        "HOUR" => numfmt::hms_from_serial(d(0)?).0 as f64,
        "MINUTE" => numfmt::hms_from_serial(d(0)?).1 as f64,
        "SECOND" => numfmt::hms_from_serial(d(0)?).2 as f64,
        "WEEKDAY" => {
            let day = weekday(d(0)?);
            (match or(1, 1.0)? as i64 {
                1 | 17 => day + 1,
                2 | 11 => (day + 6) % 7 + 1,
                3 => (day + 6) % 7,
                k @ 12..=16 => (day - (k - 10) + 7) % 7 + 1,
                _ => return Err(ErrorKind::Num),
            }) as f64
        }
        "WEEKNUM" => {
            let (s, kind) = (d(0)?.floor(), or(1, 1.0)? as i64);
            if matches!(kind, 21 | 150) {
                return Ok(Value::Number(iso_week(s)));
            }
            // The day weeks start on, from Sunday 0.
            let first = match kind {
                1 | 17 => 0,
                2 | 11 => 1,
                12..=16 => kind - 10,
                _ => return Err(ErrorKind::Num),
            };
            let start = numfmt::serial_from_ymd(numfmt::ymd_from_serial(s).0, 1, 1);
            (((s - start) as i64 + (weekday(start) - first).rem_euclid(7)) / 7 + 1) as f64
        }
        // 1: the same weeks, a day earlier.
        "ISOWEEKNUM" => iso_week(d(0)?.floor() + f64::from(u8::from(or(1, 2.0)? == 1.0))),
        "EDATE" | "EOMONTH" => {
            let (y, m, day) = numfmt::ymd_from_serial(d(0)?);
            let m = m as i64 + n(1)?.trunc() as i64;
            let last = numfmt::serial_from_ymd(y, m + 1, 0);
            let r = if name == "EDATE" { numfmt::serial_from_ymd(y, m, day as i64).min(last) } else { last };
            if r < 0.0 {
                return Err(ErrorKind::Num);
            }
            r
        }
        "DAYS" => d(0)?.floor() - d(1)?.floor(),
        "DAYS360" => days360(d(0)?, d(1)?, v.get(2).map_or(Ok(false), |v| truth(v))?),
        "YEARFRAC" => yearfrac(d(0)?.floor(), d(1)?.floor(), or(2, 0.0)? as i64)?,
        "DATEDIF" => datedif(d(0)?.floor(), d(1)?.floor(), &s(2)?)?,
        "LEN" => s(0)?.chars().count() as f64,
        "CODE" | "UNICODE" => s(0)?.chars().next().map(|c| c as u32 as f64).ok_or(VALUE)?,
        "VALUE" => num(v[0])?,
        "FIND" | "SEARCH" => {
            let (what, all, from) = (s(0)?, s(1)?, or(2, 1.0)?);
            let n = all.chars().count();
            if from < 1.0 || from as usize > n + 1 {
                return Err(VALUE);
            }
            let from = from as usize - 1;
            let tail: String = all.chars().skip(from).collect();
            let at = if name == "FIND" {
                tail.find(&what).map(|p| tail[..p].chars().count())
            } else {
                let (what, tail) = (what.to_lowercase(), tail.to_lowercase());
                if what.contains(['*', '?', '~']) {
                    let pattern = format!("{what}*");
                    tail.char_indices().enumerate().find(|(_, (b, _))| wildcard_match(&pattern, &tail[*b..])).map(|(i, _)| i)
                } else {
                    tail.find(&what).map(|p| tail[..p].chars().count())
                }
            };
            (at.ok_or(VALUE)? + from + 1) as f64
        }
        "EXACT" => return Ok(Value::Bool(s(0)? == s(1)?)),
        "NOT" => return Ok(Value::Bool(!truth(v[0])?)),
        "UPPER" => return word(s(0)?.to_uppercase()),
        "LOWER" => return word(s(0)?.to_lowercase()),
        "TRIM" => return word(s(0)?.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")),
        "CLEAN" => return word(s(0)?.chars().filter(|c| *c >= ' ').collect()),
        "PROPER" => {
            let mut last = false;
            return word(
                s(0)?
                    .chars()
                    .flat_map(|c| {
                        let start = !std::mem::replace(&mut last, c.is_alphabetic());
                        if start { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() }
                    })
                    .collect(),
            );
        }
        "CHAR" | "UNICHAR" => {
            let k = n(0)?;
            if k < 1.0 || name == "CHAR" && k > 255.0 {
                return Err(VALUE);
            }
            return char::from_u32(k as u32).map(|c| Value::Text(c.to_string())).ok_or(VALUE);
        }
        "LEFT" | "RIGHT" => {
            let (t, k) = (s(0)?, or(1, 1.0)?);
            if k < 0.0 {
                return Err(VALUE);
            }
            let skip = if name == "LEFT" { 0 } else { t.chars().count().saturating_sub(k as usize) };
            return word(t.chars().skip(skip).take(k as usize).collect());
        }
        "MID" => {
            let (from, k) = (n(1)?, n(2)?);
            if from < 1.0 || k < 0.0 {
                return Err(VALUE);
            }
            return word(s(0)?.chars().skip(from as usize - 1).take(k as usize).collect());
        }
        "REPLACE" => {
            let (t, from, k) = (s(0)?, n(1)?, n(2)?);
            if from < 1.0 || k < 0.0 {
                return Err(VALUE);
            }
            let from = from as usize - 1;
            return word(t.chars().take(from).chain(s(3)?.chars()).chain(t.chars().skip(from + k as usize)).collect());
        }
        "REPT" => {
            let (t, k) = (s(0)?, n(1)?);
            if k < 0.0 || t.len() as f64 * k > 32_767.0 {
                return Err(VALUE);
            }
            return word(t.repeat(k as usize));
        }
        "SUBSTITUTE" => {
            let (t, old, new) = (s(0)?, s(1)?, s(2)?);
            if old.is_empty() {
                return word(t);
            }
            let Some(nth) = v.get(3).filter(|v| ***v != Value::Empty) else { return word(t.replace(&old, &new)) };
            let nth = num(nth)?;
            if nth < 1.0 {
                return Err(VALUE);
            }
            return word(match t.match_indices(&old).nth(nth as usize - 1) {
                Some((at, _)) => format!("{}{new}{}", &t[..at], &t[at + old.len()..]),
                None => t,
            });
        }
        "TEXT" => {
            let code = s(1)?;
            let words = |v: &Value| word(numfmt::show_text(&v.to_text(), &code).map_or_else(|| v.to_text(), |o| o.text));
            return match (v[0], num(v[0])) {
                (Value::Error(k), _) => Err(*k),
                (Value::Bool(_), _) => words(v[0]),
                (_, Ok(n)) if code.trim() != "@" => word(numfmt::format_with_code(n, &code)),
                _ => words(v[0]),
            };
        }
        "FIXED" => {
            let digits = or(1, 2.0)?.trunc();
            let plain = v.get(2).map_or(Ok(false), |v| truth(v))?;
            let x = round(n(0)?, digits, "ROUND");
            let zeros = "0".repeat(digits.clamp(0.0, 30.0) as usize);
            let code = format!("{}{}{zeros}", if plain { "0" } else { "#,##0" }, if zeros.is_empty() { "" } else { "." });
            return word(numfmt::format_with_code(x, &code));
        }
        _ => return more::of_one(name, v),
    };
    finite(r)
}

/// 0 = Sunday to 6 = Saturday.
fn weekday(s: f64) -> i64 {
    (s.floor() as i64 + 6).rem_euclid(7)
}

fn iso_week(s: f64) -> f64 {
    // The week belongs to the year its Thursday is in.
    let thursday = s - ((weekday(s) + 6) % 7) as f64 + 3.0;
    let start = numfmt::serial_from_ymd(numfmt::ymd_from_serial(thursday).0, 1, 1);
    ((thursday - start) / 7.0).floor() + 1.0
}

fn last_of(y: i64, m: u32) -> u32 {
    numfmt::ymd_from_serial(numfmt::serial_from_ymd(y, m as i64 + 1, 0)).2
}

fn days360(a: f64, b: f64, european: bool) -> f64 {
    let ((y1, m1, d1), (y2, m2, d2)) = (numfmt::ymd_from_serial(a), numfmt::ymd_from_serial(b));
    let (mut d1, mut d2) = (d1, d2);
    if european {
        (d1, d2) = (d1.min(30), d2.min(30));
    } else {
        if d1 == last_of(y1, m1) {
            d1 = 30;
        }
        if d2 == 31 && d1 >= 30 {
            d2 = 30;
        }
    }
    ((y2 - y1) * 360) as f64 + (m2 as f64 - m1 as f64) * 30.0 + d2 as f64 - d1 as f64
}

pub(crate) fn yearfrac(a: f64, b: f64, basis: i64) -> Out<f64> {
    let (a, b) = (a.min(b), a.max(b));
    Ok(match basis {
        0 => {
            // February's end counts as the 30th in both when both are.
            let ((y1, m1, d1), (y2, m2, d2)) = (numfmt::ymd_from_serial(a), numfmt::ymd_from_serial(b));
            let feb = |y, m, d| m == 2 && d == last_of(y, 2);
            if feb(y1, m1, d1) && feb(y2, m2, d2) { ((y2 - y1) * 360) as f64 / 360.0 } else { days360(a, b, false) / 360.0 }
        }
        1 => {
            let ((y1, m1, d1), (y2, m2, d2)) = (numfmt::ymd_from_serial(a), numfmt::ymd_from_serial(b));
            let leap = |y: i64| last_of(y, 2) == 29;
            let year = if y1 == y2 || y2 == y1 + 1 && (m1, d1) >= (m2, d2) {
                // Up to a year: a leap one when its 29th of February is in it.
                let in_it = [y1, y2].iter().any(|y| leap(*y) && (a..=b).contains(&numfmt::serial_from_ymd(*y, 2, 29)));
                if y1 == y2 && leap(y1) || in_it { 366.0 } else { 365.0 }
            } else {
                (y1..=y2).map(|y| if leap(y) { 366.0 } else { 365.0 }).sum::<f64>() / (y2 - y1 + 1) as f64
            };
            (b - a) / year
        }
        2 => (b - a) / 360.0,
        3 => (b - a) / 365.0,
        4 => days360(a, b, true) / 360.0,
        _ => return Err(ErrorKind::Num),
    })
}

fn datedif(a: f64, b: f64, unit: &str) -> Out<f64> {
    if a > b {
        return Err(ErrorKind::Num);
    }
    let ((y1, m1, d1), (y2, m2, d2)) = (numfmt::ymd_from_serial(a), numfmt::ymd_from_serial(b));
    let months = (y2 - y1) * 12 + m2 as i64 - m1 as i64 - i64::from(d2 < d1);
    Ok(match unit.to_uppercase().as_str() {
        "D" => b - a,
        "M" => months as f64,
        "Y" => (months / 12) as f64,
        "YM" => (months % 12) as f64,
        "MD" => b - numfmt::serial_from_ymd(y1, m1 as i64 + months, d1 as i64),
        "YD" => {
            let turn = numfmt::serial_from_ymd(y2, m1 as i64, d1 as i64);
            b - if turn > b { numfmt::serial_from_ymd(y2 - 1, m1 as i64, d1 as i64) } else { turn }
        }
        _ => return Err(ErrorKind::Num),
    })
}

/* ── of ranges ──────────────────────────────────────────────── */

fn of_lists(ev: &Eval, name: &str, args: &[Arg]) -> Out<Value> {
    let few = |a: usize, b: usize| if (a..=b).contains(&args.len()) { Ok(()) } else { Err(VALUE) };
    let n = |i: usize| args.get(i).ok_or(VALUE).and_then(|a| num(a.one()));
    let or = |i: usize, d: f64| match args.get(i) {
        None | Some(Arg::Missing) => Ok(d),
        Some(a) => num(a.one()),
    };
    let numbered = |v: Out<f64>| v.and_then(finite);
    match name {
        "TRUE" | "FALSE" => Ok(Value::Bool(name == "TRUE")),
        "PI" => Ok(Value::Number(std::f64::consts::PI)),
        "NA" => Err(ErrorKind::NA),
        "TODAY" => few(0, 0).map(|_| Value::Number(ev.now.floor())),
        "NOW" => few(0, 0).map(|_| Value::Number(ev.now)),
        "RAND" => few(0, 0).map(|_| Value::Number(ev.roll())),
        "RANDBETWEEN" => {
            few(2, 2)?;
            let (a, b) = (n(0)?.ceil(), n(1)?.floor());
            if a > b {
                return Err(ErrorKind::Num);
            }
            Ok(Value::Number(a + (ev.roll() * (b - a + 1.0)).floor()))
        }
        "SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT" | "PRODUCT" | "MEDIAN" | "SUMSQ" | "STDEV" | "STDEV.S" | "STDEVP" | "STDEV.P" | "VAR" | "VAR.S" | "VARP" | "VAR.P" | "GEOMEAN" | "HARMEAN" | "AVEDEV"
        | "DEVSQ" | "MODE" | "MODE.SNGL" => {
            if args.is_empty() && !matches!(name, "SUM" | "COUNT" | "PRODUCT" | "AVERAGE") {
                return Err(VALUE);
            }
            if name == "COUNT" {
                // Errors and text are passed over.
                let mut k = 0;
                for a in args {
                    match a {
                        Arg::Val(v) => k += usize::from(num(v).is_ok()),
                        Arg::Missing => k += 1,
                        a => a.each(&mut |v| k += usize::from(matches!(v, Value::Number(_)))),
                    }
                }
                return Ok(Value::Number(k as f64));
            }
            if name.starts_with("MODE") && args.iter().any(|a| matches!(a, Arg::Val(Value::Text(_)))) {
                return Err(VALUE);
            }
            numbered(numbers(args).and_then(|v| aggregate(name, v)))
        }
        "AVERAGEA" | "MAXA" | "MINA" => numbered(all_numbers(args).and_then(|v| aggregate(&name[..name.len() - 1], v))),
        "COUNTA" => {
            let mut k = 0;
            args.iter().for_each(|a| a.each(&mut |v| k += usize::from(*v != Value::Empty)));
            Ok(Value::Number((k + args.iter().filter(|a| matches!(a, Arg::Missing)).count()) as f64))
        }
        "COUNTBLANK" => {
            few(1, 1)?;
            let g = args[0].grid();
            let full = g.iter().filter(|v| !matches!(v, Value::Empty) && !matches!(v, Value::Text(s) if s.is_empty())).count();
            Ok(Value::Number((g.size() - full) as f64))
        }
        "GCD" | "LCM" => {
            let v = numbers(args)?;
            if v.iter().any(|x| *x < 0.0 || *x > 9e15) {
                return Err(ErrorKind::Num);
            }
            let gcd = |mut a: f64, mut b: f64| {
                while b > 0.0 {
                    (a, b) = (b, a % b);
                }
                a
            };
            let v = v.iter().map(|x| x.trunc());
            finite(if name == "GCD" { v.fold(0.0, gcd) } else { v.fold(1.0, |a, b| if b == 0.0 { 0.0 } else { a / gcd(a, b) * b }) })
        }
        "LARGE" | "SMALL" => {
            few(2, 2)?;
            let v = sorted(numbers(&args[..1])?);
            let k = n(1)?.ceil();
            if k < 1.0 || k as usize > v.len() {
                return Err(ErrorKind::Num);
            }
            Ok(Value::Number(if name == "LARGE" { v[v.len() - k as usize] } else { v[k as usize - 1] }))
        }
        "PERCENTILE" | "PERCENTILE.INC" | "QUARTILE" | "QUARTILE.INC" => {
            few(2, 2)?;
            let v = sorted(numbers(&args[..1])?);
            let k = if name.starts_with('Q') { n(1)?.trunc() / 4.0 } else { n(1)? };
            if v.is_empty() || !(0.0..=1.0).contains(&k) {
                return Err(ErrorKind::Num);
            }
            finite(percentile(&v, k))
        }
        "RANK" | "RANK.EQ" | "RANK.AVG" => {
            few(2, 3)?;
            let (x, v, up) = (clean(n(0)?), numbers(&args[1..2])?, or(2, 0.0)? != 0.0);
            let v: Vec<f64> = v.into_iter().map(clean).collect();
            let same = v.iter().filter(|y| **y == x).count();
            if same == 0 {
                return Err(ErrorKind::NA);
            }
            let before = v.iter().filter(|y| if up { **y < x } else { **y > x }).count();
            Ok(Value::Number(before as f64 + 1.0 + if name == "RANK.AVG" { (same - 1) as f64 / 2.0 } else { 0.0 }))
        }
        "CORREL" | "SLOPE" | "INTERCEPT" | "RSQ" => {
            few(2, 2)?;
            // What goes up is named first, except for CORREL, where it does not matter.
            let p = both(&args[1], &args[0])?;
            numbered(match name {
                "CORREL" => correl(&p),
                "RSQ" => correl(&p).map(|r| r * r),
                "SLOPE" => line(&p).map(|l| l.0),
                _ => line(&p).map(|l| l.1),
            })
        }
        "FORECAST" | "FORECAST.LINEAR" => {
            few(3, 3)?;
            let (m, b) = line(&both(&args[2], &args[1])?)?;
            finite(m * n(0)? + b)
        }
        "SUMPRODUCT" => sumproduct(args),
        "AND" | "OR" | "XOR" => {
            let (mut seen, mut yes, mut bad) = (0, 0, None);
            for a in args {
                let written = matches!(a, Arg::Val(_));
                a.each(&mut |v| {
                    if !written && matches!(v, Value::Empty | Value::Text(_)) {
                        return;
                    }
                    match truth(v) {
                        Ok(b) => {
                            seen += 1;
                            yes += usize::from(b);
                        }
                        Err(k) => bad = bad.or(Some(k)),
                    }
                });
            }
            match bad {
                Some(k) => Err(k),
                None if seen == 0 => Err(VALUE),
                None => Ok(Value::Bool(match name {
                    "AND" => yes == seen,
                    "OR" => yes > 0,
                    _ => yes % 2 == 1,
                })),
            }
        }
        "N" => {
            few(1, 1)?;
            Ok(match args[0].grid().get(0, 0).unwrap_or(&EMPTY) {
                Value::Text(_) | Value::Empty => Value::Number(0.0),
                v => Value::Number(num(v)?),
            })
        }
        "T" => {
            few(1, 1)?;
            Ok(match args[0].grid().get(0, 0).unwrap_or(&EMPTY) {
                v @ (Value::Text(_) | Value::Error(_)) => v.clone(),
                _ => Value::Text(String::new()),
            })
        }
        "TYPE" => {
            few(1, 1)?;
            Ok(Value::Number(match &args[0] {
                a if a.several().is_some() => 64.0,
                a => match a.one() {
                    Value::Number(_) | Value::Empty => 1.0,
                    Value::Text(_) => 2.0,
                    Value::Bool(_) => 4.0,
                    Value::Error(_) => 16.0,
                },
            }))
        }
        "SUMIFS" | "COUNTIFS" | "AVERAGEIFS" | "MINIFS" | "MAXIFS" => conditional_many(name, args),
        "VLOOKUP" | "HLOOKUP" => table(name == "VLOOKUP", args),
        "LOOKUP" => lookup(args),
        "MATCH" => {
            few(2, 3)?;
            let g = args[1].grid();
            if g.rows != 1 && g.cols != 1 {
                return Err(ErrorKind::NA);
            }
            let mode = or(2, 1.0)?;
            position(&key(&args[0])?, &Row::all(&g), if mode == 0.0 { 0 } else { mode.signum() as i32 }).map(|i| Value::Number((i + 1) as f64)).ok_or(ErrorKind::NA)
        }
        "XMATCH" => {
            few(2, 4)?;
            let g = args[1].grid();
            if g.rows != 1 && g.cols != 1 {
                return Err(VALUE);
            }
            nearest(&key(&args[0])?, &g, or(2, 0.0)? as i32, or(3, 1.0)? as i32)?.map(|i| Value::Number((i + 1) as f64)).ok_or(ErrorKind::NA)
        }
        "XLOOKUP" => xlookup(args),
        "ADDRESS" => {
            few(2, 5)?;
            let (r, c, kind) = (n(0)?, n(1)?, or(2, 1.0)? as i64);
            if r < 1.0 || c < 1.0 || r > MAX_ROWS as f64 || c > MAX_COLS as f64 {
                return Err(VALUE);
            }
            let a1 = args.get(3).is_none_or(|a| matches!(a, Arg::Missing) || truth(a.one()).unwrap_or(true));
            let (r, c) = (r as u32, c as u32);
            let (row, col) = (matches!(kind, 1 | 2), matches!(kind, 1 | 3));
            let cell = if a1 {
                format!("{}{}{}{r}", if col { "$" } else { "" }, col_name(c - 1), if row { "$" } else { "" })
            } else {
                let part = |l: &str, n: u32, fixed: bool| if fixed { format!("{l}{n}") } else { format!("{l}[{n}]") };
                format!("{}{}", part("R", r, row), part("C", c, col))
            };
            Ok(Value::Text(match args.get(4) {
                Some(s) => {
                    let s = text(s.one())?;
                    // `[Book1]Sheet1` stands without quotes when both names could.
                    let bare = |n: &str| !crate::engine::quote_sheet(n).starts_with('\'');
                    let plain = s.strip_prefix('[').and_then(|s| s.split_once(']')).is_some_and(|(f, n)| bare(f) && bare(n));
                    format!("{}!{cell}", if plain { s } else { crate::engine::quote_sheet(&s) })
                }
                None => cell,
            }))
        }
        "TEXTJOIN" => {
            if args.len() < 3 {
                return Err(VALUE);
            }
            let (between, skip) = (text(args[0].grid().get(0, 0).unwrap_or(&EMPTY))?, truth(args[1].one())?);
            let (mut parts, mut bad) = (Vec::new(), None);
            for a in &args[2..] {
                let mut put = |v: &Value| match text(v) {
                    Ok(t) if skip && t.is_empty() => {}
                    Ok(t) => parts.push(t),
                    Err(k) => bad = bad.or(Some(k)),
                };
                a.each(&mut put);
                // Empty cells after the last one held count too.
                if let (Arg::Range(g), false) = (a, skip) {
                    (g.held()..g.size().min(g.held() + 40_000)).for_each(|_| put(&EMPTY));
                }
            }
            bad.map_or(Ok(Value::Text(parts.join(&between))), Err)
        }
        "CONCAT" | "CONCATENATE" => {
            let (mut s, mut bad) = (String::new(), None);
            args.iter().for_each(|a| {
                a.each(&mut |v| match text(v) {
                    Ok(t) => s.push_str(&t),
                    Err(k) => bad = bad.or(Some(k)),
                })
            });
            bad.map_or(Ok(Value::Text(s)), Err)
        }
        "NETWORKDAYS" | "WORKDAY" => {
            few(2, 3)?;
            let free: Vec<i64> = match args.get(2) {
                Some(a) => {
                    let mut v = Vec::new();
                    a.each(&mut |x| v.extend(date(x).ok().filter(|_| *x != Value::Empty).map(|d| d as i64)));
                    v
                }
                None => Vec::new(),
            };
            let works = |d: i64| !matches!(weekday(d as f64), 0 | 6) && !free.contains(&d);
            let from = date(args[0].one())?.floor() as i64;
            if name == "NETWORKDAYS" {
                let to = date(args[1].one())?.floor() as i64;
                let (a, b) = (from.min(to), from.max(to));
                if b - a > 1_000_000 {
                    return Err(ErrorKind::Num);
                }
                let k = (a..=b).filter(|d| works(*d)).count() as f64;
                return Ok(Value::Number(if to < from { -k } else { k }));
            }
            let (mut left, mut at) = (n(1)?.trunc() as i64, from);
            if left.abs() > 1_000_000 {
                return Err(ErrorKind::Num);
            }
            while left != 0 {
                at += left.signum();
                if works(at) {
                    left -= left.signum();
                }
            }
            if at < 0 { Err(ErrorKind::Num) } else { Ok(Value::Number(at as f64)) }
        }
        "PMT" => {
            few(3, 5)?;
            numbered(Ok(payment(n(0)?, n(1)?, n(2)?, or(3, 0.0)?, or(4, 0.0)?)))
        }
        "IPMT" | "PPMT" => {
            few(4, 6)?;
            let (rate, at, count, now, then, first) = (n(0)?, n(1)?, n(2)?, n(3)?, or(4, 0.0)?, or(5, 0.0)?);
            if at < 1.0 || at > count {
                return Err(ErrorKind::Num);
            }
            let pay = payment(rate, count, now, then, first);
            let mut part = future(rate, at - 1.0, pay, now, first) * rate;
            if first != 0.0 {
                part = if at == 1.0 { 0.0 } else { part / (1.0 + rate) };
            }
            finite(if name == "IPMT" { part } else { pay - part })
        }
        "FV" => {
            few(3, 5)?;
            finite(future(n(0)?, n(1)?, or(2, 0.0)?, or(3, 0.0)?, or(4, 0.0)?))
        }
        "PV" => {
            few(3, 5)?;
            let (r, k, pay, then, first) = (n(0)?, n(1)?, or(2, 0.0)?, or(3, 0.0)?, or(4, 0.0)?);
            if r == 0.0 {
                return finite(-then - pay * k);
            }
            let g = (1.0 + r).powf(k);
            finite(-(then + pay * (1.0 + r * first) * (g - 1.0) / r) / g)
        }
        "NPER" => {
            few(3, 5)?;
            let (r, pay, now, then, first) = (n(0)?, n(1)?, n(2)?, or(3, 0.0)?, or(4, 0.0)?);
            if r == 0.0 {
                return if pay == 0.0 { Err(ErrorKind::Num) } else { finite(-(now + then) / pay) };
            }
            let p = pay * (1.0 + r * first);
            finite(((p - then * r) / (now * r + p)).ln() / (1.0 + r).ln())
        }
        "RATE" => {
            few(3, 6)?;
            let (k, pay, now, then, first, guess) = (n(0)?, n(1)?, n(2)?, or(3, 0.0)?, or(4, 0.0)?, or(5, 0.1)?);
            root(guess, |r| -future(r, k, pay, now, first) + then)
        }
        "NPV" => {
            if args.len() < 2 {
                return Err(VALUE);
            }
            let r = n(0)?;
            if r == -1.0 {
                return Err(ErrorKind::Div0);
            }
            finite(numbers(&args[1..])?.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32 + 1)).sum())
        }
        "IRR" => {
            few(1, 2)?;
            let v = numbers(&args[..1])?;
            if !(v.iter().any(|x| *x > 0.0) && v.iter().any(|x| *x < 0.0)) {
                return Err(ErrorKind::Num);
            }
            root(or(1, 0.1)?, |r| v.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32)).sum())
        }
        "SLN" => {
            few(3, 3)?;
            if n(2)? == 0.0 {
                return Err(ErrorKind::Div0);
            }
            finite((n(0)? - n(1)?) / n(2)?)
        }
        _ => more::of_lists(name, args),
    }
}

/// What there is after `n` payments.
fn future(r: f64, n: f64, pay: f64, now: f64, first: f64) -> f64 {
    if r == 0.0 {
        return -(now + pay * n);
    }
    let g = (1.0 + r).powf(n);
    -(now * g + pay * (1.0 + r * first) * (g - 1.0) / r)
}

fn payment(r: f64, n: f64, now: f64, then: f64, first: f64) -> f64 {
    if r == 0.0 {
        return -(now + then) / n;
    }
    let g = (1.0 + r).powf(n);
    -(now * g + then) * r / ((1.0 + r * first) * (g - 1.0))
}

/// Where `f` is 0, near `x`.
pub(crate) fn root(x: f64, f: impl Fn(f64) -> f64) -> Out<Value> {
    let (mut a, mut b) = (x, x + 0.01);
    let (mut fa, mut fb) = (f(a), f(b));
    for _ in 0..200 {
        if !fa.is_finite() || !fb.is_finite() {
            break;
        }
        if fb.abs() < 1e-9 || (b - a).abs() < 1e-14 {
            return if fb.abs() < 1e-3 { finite(b) } else { Err(ErrorKind::Num) };
        }
        if fa == fb {
            break;
        }
        let c = b - fb * (b - a) / (fb - fa);
        // Never past losing it all.
        let c = if c <= -1.0 { (b - 1.0) / 2.0 } else { c };
        (a, fa) = (b, fb);
        (b, fb) = (c, f(c));
    }
    Err(ErrorKind::Num)
}

fn sumproduct(args: &[Arg]) -> Out<Value> {
    let grids: Vec<Rc<Grid>> = args.iter().map(Arg::grid).collect();
    let Some(first) = grids.first() else { return Err(VALUE) };
    if grids.iter().any(|g| (g.rows, g.cols) != (first.rows, first.cols)) {
        return Err(VALUE);
    }
    // One cell each: they are multiplied as such.
    if grids.len() > 1 && first.size() == 1 && grids.iter().any(|g| matches!(g.get(0, 0), Some(Value::Text(_)))) {
        return Err(VALUE);
    }
    let (rows, cols) = grids.iter().fold((usize::MAX, usize::MAX), |a, g| (a.0.min(g.used.0), a.1.min(g.used.1)));
    let mut sum = 0.0;
    for r in 0..rows {
        for c in 0..cols {
            let mut p = 1.0;
            for g in &grids {
                match g.get(r, c) {
                    Some(Value::Number(n)) => p *= n,
                    Some(Value::Error(k)) => return Err(*k),
                    _ => p = 0.0,
                }
            }
            sum += p;
        }
    }
    finite(sum)
}

fn subtotal<'s>(ev: &Eval<'s>, name: &str, raw: &[Expr]) -> Out<Arg<'s>> {
    let skip = if name == "SUBTOTAL" { 1 } else { 2 };
    if raw.len() <= skip {
        return Err(VALUE);
    }
    let kind = num(ev.eval(&raw[0]).one())? as i64;
    // From 101 on, and `AGGREGATE`, also without the rows hidden by hand.
    let by_hand = skip == 2 || kind > 100;
    let (kind, how) = if skip == 1 { (if kind > 100 { kind - 100 } else { kind }, 0) } else { (kind, num(ev.eval(&raw[1]).one())? as i64) };
    // 0 to 3 and 5, 7 leave out hidden rows; 2, 3, 6, 7 errors; 0 to 3 other totals.
    let (hidden, errors, totals) = if skip == 1 { (true, false, true) } else { (matches!(how, 1 | 3 | 5 | 7), matches!(how, 2 | 3 | 6 | 7), how < 4) };
    let of = ["AVERAGE", "COUNT", "COUNTA", "MAX", "MIN", "PRODUCT", "STDEV", "STDEVP", "SUM", "VAR", "VARP", "MEDIAN", "MODE"];
    let mut v = Vec::new();
    let mut full = 0;
    let last = if kind >= 14 { skip + 1 } else { raw.len() };
    for e in &raw[skip..last.min(raw.len())] {
        let a = ev.eval(e);
        let g = a.grid();
        for r in 0..g.used.0 {
            for c in 0..g.used.1 {
                if let Some(at) = g.from.map(|f| Key { sheet: f.0.sheet, row: f.0.row + r as u32, col: f.0.col + c as u32 }) {
                    if hidden && (ev.is_hidden(at) || by_hand && ev.is_concealed(at)) {
                        continue;
                    }
                    if totals && ev.formula(at).is_some_and(|f| f.to_uppercase().contains("SUBTOTAL(") || f.to_uppercase().contains("AGGREGATE(")) {
                        continue;
                    }
                }
                match g.get(r, c).unwrap_or(&EMPTY) {
                    Value::Empty => {}
                    Value::Error(_) if errors => {}
                    Value::Error(_) if kind == 2 => {}
                    Value::Error(_) if kind == 3 => full += 1,
                    Value::Error(k) => return Err(*k),
                    Value::Number(n) => {
                        v.push(*n);
                        full += 1;
                    }
                    _ => full += 1,
                }
            }
        }
    }
    let k = |i: usize| raw.get(i).map_or(Err(VALUE), |e| num(ev.eval(e).one()));
    let r = match kind {
        3 => full as f64,
        1..=13 => aggregate(of[kind as usize - 1], v)?,
        14 | 15 => {
            let (v, n) = (sorted(v), k(3)?);
            if n < 1.0 || n as usize > v.len() {
                return Err(ErrorKind::Num);
            }
            if kind == 14 { v[v.len() - n as usize] } else { v[n as usize - 1] }
        }
        16 | 17 => {
            let (v, n) = (sorted(v), if kind == 17 { k(3)?.trunc() / 4.0 } else { k(3)? });
            if v.is_empty() || !(0.0..=1.0).contains(&n) {
                return Err(ErrorKind::Num);
            }
            percentile(&v, n)
        }
        18 | 19 => more::exclusive(v, if kind == 19 { k(3)?.trunc() / 4.0 } else { k(3)? })?,
        _ => return Err(VALUE),
    };
    finite(r).map(Arg::Val)
}

/* ── conditions ─────────────────────────────────────────────── */

fn criterion(a: &Arg) -> Out<Criterion> {
    match a.one() {
        Value::Error(k) if a.several().is_some() => Err(*k),
        v => Ok(Criterion::new(v)),
    }
}

/// The places of a range that match, among those held and `more` rows and columns.
fn hits(g: &Grid, c: &Criterion, used: (usize, usize), f: &mut dyn FnMut(usize, usize)) {
    if let Some(list) = c.exact().and_then(|k| g.find(&k)) {
        for i in list {
            f(*i as usize / g.used.1, *i as usize % g.used.1);
        }
        return;
    }
    for r in 0..used.0.min(g.rows) {
        for k in 0..used.1.min(g.cols) {
            if g.get(r, k).is_some_and(|v| c.matches(v)) {
                f(r, k);
            }
        }
    }
}

fn conditional<'s>(ev: &Eval<'s>, name: &str, raw: &[Expr]) -> Out<Arg<'s>> {
    if raw.len() < 2 || raw.len() > 3 || name == "COUNTIF" && raw.len() != 2 {
        return Err(VALUE);
    }
    let range = ev.eval(&raw[0]).grid();
    let crit = ev.eval(&raw[1]);
    if let Some(list) = crit.several() {
        // One for each of a list of conditions.
        let v: Vec<Value> = (0..list.held()).map(|i| tally(ev, name, &range, raw, &Criterion::new(list.at(i))).unwrap_or_else(Value::Error)).collect();
        return Ok(Arg::Range(Rc::new(Grid::own(list.used.0, list.used.1, v))));
    }
    tally(ev, name, &range, raw, &criterion(&crit)?).map(Arg::Val)
}

fn tally(ev: &Eval, name: &str, range: &Grid, raw: &[Expr], c: &Criterion) -> Out<Value> {
    // What is added up starts where its range does and is as big as the one asked.
    let target = match raw.get(2) {
        Some(e) => {
            let a = ev.eval(e);
            let from = match &a {
                Arg::Cell(_, k) => Some((*k, *k)),
                Arg::Range(g) => g.from,
                _ => None,
            };
            match from {
                Some((k, _)) => {
                    let (r, q) = (k.row as usize + range.rows - 1, k.col as usize + range.cols - 1);
                    Some(ev.range(k, Key { sheet: k.sheet, row: r.min(MAX_ROWS as usize) as u32, col: q.min(MAX_COLS as usize - 1) as u32 }).grid())
                }
                None => Some(a.grid()),
            }
        }
        None => None,
    };
    let empty = c.matches(&EMPTY);
    let used = match &target {
        Some(t) if empty => (range.used.0.max(t.used.0), range.used.1.max(t.used.1)),
        _ => range.used,
    };
    let (mut sum, mut count, mut bad) = (0.0, 0usize, None);
    hits(range, c, used, &mut |r, k| {
        if name == "COUNTIF" {
            count += 1;
            return;
        }
        match target.as_deref().unwrap_or(range).get(r, k) {
            Some(Value::Number(n)) => {
                sum += n;
                count += 1;
            }
            Some(Value::Error(k)) => bad = bad.or(Some(*k)),
            _ => {}
        }
    });
    if let Some(k) = bad {
        return Err(k);
    }
    match name {
        "COUNTIF" => Ok(Value::Number((count + if empty { range.size() - range.held() } else { 0 }) as f64)),
        "SUMIF" => finite(sum),
        _ if count == 0 => Err(ErrorKind::Div0),
        _ => finite(sum / count as f64),
    }
}

/// SUMIFS, AVERAGEIFS, MINIFS, MAXIFS (what is added up first) and COUNTIFS: every range
/// must match its condition.
fn conditional_many(name: &str, args: &[Arg]) -> Out<Value> {
    let (target, pairs) = if name == "COUNTIFS" { (None, args) } else { args.split_first().map(|(t, r)| (Some(t.grid()), r)).ok_or(VALUE)? };
    if pairs.is_empty() || pairs.len() % 2 != 0 {
        return Err(VALUE);
    }
    let mut conds = Vec::new();
    for p in pairs.chunks(2) {
        conds.push((p[0].grid(), criterion(&p[1])?));
    }
    let size = target.as_ref().map_or((conds[0].0.rows, conds[0].0.cols), |t| (t.rows, t.cols));
    if conds.iter().any(|(g, _)| (g.rows, g.cols) != size) {
        return Err(VALUE);
    }
    let blank = conds.iter().all(|(_, c)| c.matches(&EMPTY));
    let used = conds.iter().map(|c| c.0.used).chain(target.iter().map(|t| t.used)).fold((0, 0), |a, u| (a.0.max(u.0), a.1.max(u.1)));
    // The one an index answers goes first, else the first that no empty cell matches.
    let lead = conds.iter().position(|(g, c)| c.exact().is_some() && g.held() >= 24).or_else(|| conds.iter().position(|(_, c)| !c.matches(&EMPTY))).unwrap_or(0);
    let (mut v, mut count, mut bad) = (Vec::new(), 0usize, None);
    let (g, c) = &conds[lead];
    hits(g, c, used, &mut |r, k| {
        if !conds.iter().enumerate().all(|(i, (g, c))| i == lead || g.get(r, k).is_some_and(|v| c.matches(v))) {
            return;
        }
        match target.as_ref().map(|t| t.get(r, k).unwrap_or(&EMPTY)) {
            None => count += 1,
            Some(Value::Number(n)) => v.push(*n),
            Some(Value::Error(k)) => bad = bad.or(Some(*k)),
            _ => {}
        }
    });
    if let Some(k) = bad {
        return Err(k);
    }
    match name {
        "COUNTIFS" => Ok(Value::Number((count + if blank { size.0 * size.1 - used.0 * used.1 } else { 0 }) as f64)),
        "SUMIFS" => aggregate("SUM", v).and_then(finite),
        "AVERAGEIFS" => aggregate("AVERAGE", v).and_then(finite),
        "MINIFS" => aggregate("MIN", v).and_then(finite),
        _ => aggregate("MAX", v).and_then(finite),
    }
}

/* ── lookups ────────────────────────────────────────────────── */

/// What is looked for (an error stops it); nothing is 0.
fn key(a: &Arg) -> Out<Value> {
    match a.one() {
        Value::Error(k) => Err(*k),
        Value::Empty => Ok(Value::Number(0.0)),
        v => Ok(v.clone()),
    }
}

/// A row or a column of a grid.
struct Row<'g, 's> {
    g: &'g Grid<'s>,
    /// The step from one to the next, among those held.
    step: usize,
    len: usize,
    /// Every place of the grid is in it.
    whole: bool,
}

impl<'g, 's> Row<'g, 's> {
    /// All of a grid that is one row or one column.
    fn all(g: &'g Grid<'s>) -> Row<'g, 's> {
        Row { g, step: 1, len: g.held(), whole: true }
    }

    fn first(g: &'g Grid<'s>, vertical: bool) -> Row<'g, 's> {
        if vertical { Row { g, step: g.used.1, len: if g.used.1 == 0 { 0 } else { g.used.0 }, whole: g.used.1 == 1 } } else { Row { g, step: 1, len: if g.used.0 == 0 { 0 } else { g.used.1 }, whole: g.used.0 == 1 } }
    }

    fn at(&self, i: usize) -> &Value {
        self.g.at(i * self.step)
    }
}

/// An exact match: the same kind and equal, text ignoring case, with `*` and `?` when `wild`.
fn equal(key: &Value, v: &Value, wild: bool) -> bool {
    match (key, v) {
        (Value::Text(k), Value::Text(s)) if wild && k.contains(['*', '?', '~']) => wildcard_match(&k.to_lowercase(), &s.to_lowercase()),
        (Value::Text(_), Value::Text(_)) | (Value::Number(_), Value::Number(_)) | (Value::Bool(_), Value::Bool(_)) => compare(key, v) == Ordering::Equal,
        _ => false,
    }
}

fn same_kind(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Number(_), Value::Number(_)) | (Value::Text(_), Value::Text(_)) | (Value::Bool(_), Value::Bool(_)))
}

/// Where `key` is: exactly (`mode` 0), or in a list that goes up the last one not above it
/// (1), in one that goes down the last not below it (-1).
fn position(key: &Value, row: &Row, mode: i32) -> Option<usize> {
    if mode == 0 {
        let wild = matches!(key, Value::Text(k) if k.contains(['*', '?', '~']));
        if !wild {
            if let Some(list) = Look::of(key).and_then(|k| row.g.find(&k)) {
                // In the order of the grid: the first of this row or column.
                return if row.whole { list.first().map(|i| *i as usize) } else if row.step == 1 { list.first().map(|i| *i as usize).filter(|i| *i < row.len) } else { list.iter().map(|i| *i as usize).find(|i| i % row.step == 0).map(|i| i / row.step) };
            }
        }
        return (0..row.len).find(|i| equal(key, row.at(*i), true));
    }
    let mut best = None;
    if mode < 0 {
        for i in (0..row.len).filter(|i| same_kind(key, row.at(*i))) {
            if compare(row.at(i), key) == Ordering::Less {
                break;
            }
            best = Some(i);
        }
        return best;
    }
    // By halves, over what is of another kind: in a list out of order it finds what the
    // other programs find.
    let (mut lo, mut hi) = (0, row.len);
    while lo < hi {
        let mid = lo + (hi - lo - 1) / 2;
        match (mid..hi).find(|i| same_kind(key, row.at(*i))) {
            Some(i) => match compare(row.at(i), key) {
                Ordering::Less => {
                    best = Some(i);
                    lo = i + 1;
                }
                // The last of those that follow and are the same.
                Ordering::Equal => return (i + 1..hi).filter(|n| same_kind(key, row.at(*n))).take_while(|n| compare(row.at(*n), key) == Ordering::Equal).last().or(Some(i)),
                Ordering::Greater => hi = mid,
            },
            _ => hi = mid,
        }
    }
    best
}

fn table(vertical: bool, args: &[Arg]) -> Out<Value> {
    if args.len() < 3 || args.len() > 4 {
        return Err(VALUE);
    }
    let key = key(&args[0])?;
    let g = args[1].grid();
    let n = num(args[2].one())?.trunc();
    let near = match args.get(3) {
        None => true,
        Some(Arg::Missing) => false,
        Some(a) => truth(a.one())?,
    };
    if n < 1.0 {
        return Err(VALUE);
    }
    let n = n as usize;
    if n > if vertical { g.cols } else { g.rows } {
        return Err(ErrorKind::Ref);
    }
    let i = position(&key, &Row::first(&g, vertical), i32::from(near)).ok_or(ErrorKind::NA)?;
    Ok(if vertical { g.get(i, n - 1) } else { g.get(n - 1, i) }.cloned().unwrap_or(Value::Empty))
}

fn lookup(args: &[Arg]) -> Out<Value> {
    if args.len() < 2 || args.len() > 3 {
        return Err(VALUE);
    }
    let key = key(&args[0])?;
    let g = args[1].grid();
    // Along the longer side; the answer is in the other list, or in the last row or column.
    let vertical = g.rows >= g.cols;
    let row = Row::first(&g, vertical);
    let i = match position(&key, &row, 1) {
        Some(i) => i,
        None => return Err(ErrorKind::NA),
    };
    Ok(match args.get(2).map(Arg::grid) {
        Some(r) => if r.cols == 1 { r.get(i, 0) } else { r.get(0, i) }.cloned().ok_or(ErrorKind::NA)?,
        None => if vertical { g.get(i, g.cols - 1) } else { g.get(g.rows - 1, i) }.cloned().unwrap_or(Value::Empty),
    })
}

fn index<'s>(ev: &Eval<'s>, raw: &[Expr]) -> Out<Arg<'s>> {
    if raw.len() < 2 || raw.len() > 3 {
        return Err(VALUE);
    }
    let a = ev.eval(&raw[0]);
    if let (Value::Error(k), None) = (a.one(), a.several()) {
        return Err(*k);
    }
    let g = a.grid();
    let n = |i: usize| match raw.get(i).map(|e| ev.eval(e)) {
        None | Some(Arg::Missing) => Ok(0),
        Some(v) => num(v.one()).and_then(|n| if n >= 0.0 { Ok(n as usize) } else { Err(VALUE) }),
    };
    let (x, y) = (n(1)?, n(2)?);
    // One number into a single row counts along it.
    let (r, c) = if raw.len() == 2 && g.rows == 1 { (1, x) } else if raw.len() == 2 && g.cols == 1 { (x, 1) } else { (x, y) };
    if r > g.rows || c > g.cols {
        return Err(ErrorKind::Ref);
    }
    // 0 is all of them.
    let (r, c) = (if g.rows == 1 { 1 } else { r }, if g.cols == 1 { 1 } else { c });
    if let Some((from, to)) = g.from {
        let (a, b) = (if r == 0 { (from.row, to.row) } else { (from.row + r as u32 - 1, from.row + r as u32 - 1) }, if c == 0 { (from.col, to.col) } else { (from.col + c as u32 - 1, from.col + c as u32 - 1) });
        if (r == 0 || c == 0) && ev.deep.get() < 2 {
            return Err(VALUE);
        }
        return Ok(cells(ev, Key { sheet: from.sheet, row: a.0, col: b.0 }, Key { sheet: from.sheet, row: a.1, col: b.1 }));
    }
    if r > 0 && c > 0 {
        return Ok(g.get(r - 1, c - 1).cloned().ok_or(ErrorKind::Ref)?.into());
    }
    let (rows, cols) = (if r == 0 { 0..g.used.0 } else { r - 1..r }, if c == 0 { 0..g.used.1 } else { c - 1..c });
    let v: Vec<Value> = rows.clone().flat_map(|r| cols.clone().map(move |c| (r, c))).map(|(r, c)| g.get(r, c).cloned().unwrap_or(Value::Empty)).collect();
    Ok(Arg::Range(Rc::new(Grid::own(rows.len(), cols.len(), v))))
}

/// Where a key is by the rules of XLOOKUP: `mode` 0 exact, 2 with wildcards, -1 or the
/// next smaller, 1 or the next larger; `way` below 0: the last one first.
fn nearest(key: &Value, g: &Grid, mode: i32, way: i32) -> Out<Option<usize>> {
    if !(-1..=2).contains(&mode) {
        return Err(VALUE);
    }
    let row = Row::all(g);
    if way > 0 && mode != 2 {
        if let Some(list) = Look::of(key).and_then(|k| g.find(&k)) {
            if let Some(i) = list.first() {
                return Ok(Some(*i as usize));
            }
            if mode == 0 {
                return Ok(None);
            }
        }
    }
    let order = |i: usize| if way < 0 { row.len - 1 - i } else { i };
    if let Some(i) = (0..row.len).map(order).find(|i| equal(key, row.at(*i), mode == 2)) {
        return Ok(Some(i));
    }
    if mode == 0 || mode == 2 {
        return Ok(None);
    }
    let side = if mode < 0 { Ordering::Less } else { Ordering::Greater };
    let mut best: Option<usize> = None;
    for i in (0..row.len).map(order) {
        let v = row.at(i);
        if same_kind(key, v) && compare(v, key) == side && best.is_none_or(|b| compare(v, row.at(b)) == side.reverse()) {
            best = Some(i);
        }
    }
    Ok(best)
}

fn xlookup(args: &[Arg]) -> Out<Value> {
    if args.len() < 3 || args.len() > 6 {
        return Err(VALUE);
    }
    let key = key(&args[0])?;
    let (look, ret) = (args[1].grid(), args[2].grid());
    if look.rows != 1 && look.cols != 1 {
        return Err(VALUE);
    }
    let vertical = look.cols == 1 && look.rows > 1 || look.size() == 1 && ret.rows >= ret.cols;
    if look.size() != if vertical { ret.rows } else { ret.cols } {
        return Err(VALUE);
    }
    let n = |i: usize, d: f64| match args.get(i) {
        None | Some(Arg::Missing) => Ok(d),
        Some(a) => num(a.one()),
    };
    match nearest(&key, &look, n(4, 0.0)? as i32, n(5, 1.0)? as i32)? {
        Some(i) => Ok(if vertical { ret.get(i, 0) } else { ret.get(0, i) }.cloned().unwrap_or(Value::Empty)),
        None => match args.get(3) {
            None | Some(Arg::Missing) => Err(ErrorKind::NA),
            Some(a) => Ok(a.one().clone()),
        },
    }
}

/// `*` any run, `?` any one character, `~` before one that is meant (both lower case).
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '~' && pi + 1 < p.len() && p[pi + 1] == t[ti] {
            pi += 2;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_in_order() {
        assert!(FUNCTIONS.is_sorted(), "it is searched by halves");
    }
}
