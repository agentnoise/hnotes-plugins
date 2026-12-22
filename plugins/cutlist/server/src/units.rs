//! Lengths: units, reading numbers as people type them (`22`, `22.5`, `3/4`,
//! `1-1/2`, `22,5`) and writing them back (inches as fractions to 1/32).
//! Everything inside the plugin is in millimetres.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    In,
    Mm,
    Cm,
    Ft,
    M,
}

impl Unit {
    /// Millimetres per unit.
    pub fn mm(self) -> f64 {
        match self {
            Unit::In => 25.4,
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
            Unit::Ft => 304.8,
            Unit::M => 1000.0,
        }
    }

    /// Any unit a size can be written in (`in`, `"`, `mm`, `cm`, `m`, `ft`, `'`).
    pub fn parse(s: &str) -> Option<Unit> {
        match s.to_ascii_lowercase().as_str() {
            "in" | "inch" | "inches" | "\"" | "\u{201d}" | "\u{2033}" | "''" => Some(Unit::In),
            "mm" => Some(Unit::Mm),
            "cm" => Some(Unit::Cm),
            "m" => Some(Unit::M),
            "ft" | "foot" | "feet" | "'" | "\u{2019}" | "\u{2032}" => Some(Unit::Ft),
            _ => None,
        }
    }

    /// A unit a whole block can be measured in (`units:` and the setting).
    pub fn parse_block(s: &str) -> Option<Unit> {
        match Unit::parse(s.trim())? {
            u @ (Unit::In | Unit::Mm | Unit::Cm) => Some(u),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Unit::In => "in",
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::Ft => "ft",
            Unit::M => "m",
        }
    }
}

/// A plain number as typed: `22`, `22.5`, `.5`, `22,5`, `3/4`, `1-1/2`.
/// No sign, no exponent.
pub fn parse_number(s: &str) -> Option<f64> {
    if let Some((whole, frac)) = s.split_once('-') {
        let w = parse_plain(whole)?;
        if w.fract() != 0.0 || !frac.contains('/') {
            return None;
        }
        return Some(w + parse_fraction(frac)?);
    }
    if s.contains('/') {
        return parse_fraction(s);
    }
    parse_plain(s)
}

fn parse_plain(s: &str) -> Option<f64> {
    if !s.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut seps = 0;
    for b in s.bytes() {
        match b {
            b'0'..=b'9' => {}
            b'.' | b',' => seps += 1,
            _ => return None,
        }
    }
    if seps > 1 {
        return None;
    }
    s.replace(',', ".").parse().ok()
}

fn parse_fraction(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/')?;
    if a.is_empty()
        || b.is_empty()
        || !a.bytes().all(|c| c.is_ascii_digit())
        || !b.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (b > 0.0).then(|| a / b)
}

/// A number with an optional unit stuck to it: `24`, `24in`, `3/4"`,
/// `600mm`, `8'`. `None` when it isn't one.
pub fn number_with_unit(tok: &str) -> Option<(f64, Option<Unit>)> {
    let split = tok
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '/' | '-')))
        .unwrap_or(tok.len());
    let (num, unit) = tok.split_at(split);
    let v = parse_number(num)?;
    if unit.is_empty() {
        Some((v, None))
    } else {
        Some((v, Some(Unit::parse(unit)?)))
    }
}

/// One length typed on its own (`kerf: 1/8`, the kerf setting): a number,
/// a mixed number (`1 1/2`), with an optional unit (`3mm`, `1/8 in`).
pub fn parse_length(s: &str, default: Unit) -> Option<f64> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let (mut v, mut unit, rest) = match words.as_slice() {
        [] => return None,
        [w, rest @ ..] => {
            let (v, u) = number_with_unit(w)?;
            (v, u, rest)
        }
    };
    let mut rest = rest;
    if let [f, tail @ ..] = rest {
        if unit.is_none() && v.fract() == 0.0 && f.contains('/') && !f.contains('-') {
            if let Some((fv, fu)) = number_with_unit(f) {
                if fv < 1.0 {
                    v += fv;
                    unit = fu;
                    rest = tail;
                }
            }
        }
    }
    match rest {
        [] => {}
        [u] if unit.is_none() => unit = Some(Unit::parse(u)?),
        _ => return None,
    }
    Some(v * unit.unwrap_or(default).mm())
}

/// A length in `unit`, without the unit: inches as whole and fraction
/// (`22 1/2`, `3/4`, to 1/32), metric to 0.1 mm / 0.01 cm.
pub fn format(mm: f64, unit: Unit) -> String {
    match unit {
        Unit::In => {
            let v = mm / 25.4;
            let n = (v * 32.0).round() as i64;
            let (whole, mut num) = (n / 32, n % 32);
            let mut den = 32;
            while num != 0 && num % 2 == 0 {
                num /= 2;
                den /= 2;
            }
            match (whole, num) {
                (w, 0) => w.to_string(),
                (0, n) => format!("{n}/{den}"),
                (w, n) => format!("{w} {n}/{den}"),
            }
        }
        Unit::Cm | Unit::Ft | Unit::M => trim(format!("{:.2}", mm / unit.mm())),
        Unit::Mm => trim(format!("{:.1}", mm)),
    }
}

fn trim(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number("22"), Some(22.0));
        assert_eq!(parse_number("22.5"), Some(22.5));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("22,5"), Some(22.5));
        assert_eq!(parse_number("3/4"), Some(0.75));
        assert_eq!(parse_number("1-1/2"), Some(1.5));
        for bad in [
            "", "abc", "1/0", "1.2.3", "-3", "1-2", "/4", "3/", "1.5-1/2",
        ] {
            assert_eq!(parse_number(bad), None, "{bad}");
        }
    }

    #[test]
    fn numbers_with_units() {
        assert_eq!(number_with_unit("24"), Some((24.0, None)));
        assert_eq!(number_with_unit("24in"), Some((24.0, Some(Unit::In))));
        assert_eq!(number_with_unit("3/4\""), Some((0.75, Some(Unit::In))));
        assert_eq!(number_with_unit("600mm"), Some((600.0, Some(Unit::Mm))));
        assert_eq!(number_with_unit("8'"), Some((8.0, Some(Unit::Ft))));
        assert_eq!(number_with_unit("60CM"), Some((60.0, Some(Unit::Cm))));
        assert_eq!(number_with_unit("24furlongs"), None);
        assert_eq!(number_with_unit("Leg"), None);
    }

    #[test]
    fn lengths() {
        assert!(close(parse_length("1/8", Unit::In).unwrap(), 3.175));
        assert!(close(parse_length("1 1/2", Unit::In).unwrap(), 38.1));
        assert!(close(parse_length("1 1/2 in", Unit::Mm).unwrap(), 38.1));
        assert!(close(parse_length("3mm", Unit::In).unwrap(), 3.0));
        assert!(close(parse_length("3", Unit::Mm).unwrap(), 3.0));
        assert!(close(parse_length("0.3 cm", Unit::Mm).unwrap(), 3.0));
        assert_eq!(parse_length("", Unit::In), None);
        assert_eq!(parse_length("1/8 in in", Unit::In), None);
        assert_eq!(parse_length("thin", Unit::In), None);
    }

    #[test]
    fn formatting() {
        assert_eq!(format(22.5 * 25.4, Unit::In), "22 1/2");
        assert_eq!(format(0.75 * 25.4, Unit::In), "3/4");
        assert_eq!(format(96.0 * 25.4, Unit::In), "96");
        assert_eq!(format(3.175, Unit::In), "1/8");
        assert_eq!(format(1220.0, Unit::Mm), "1220");
        assert_eq!(format(3.26, Unit::Mm), "3.3");
        assert_eq!(format(1225.0, Unit::Cm), "122.5");
    }
}
