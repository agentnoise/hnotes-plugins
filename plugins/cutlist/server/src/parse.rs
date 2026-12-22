//! The `cutlist` block format. One `key: value` per line:
//!
//! ```text
//! units: in                          # in, mm or cm
//! kerf: 1/8                          # saw blade width
//! stock: Plywood 48 x 96 x 3/4  x2   # name, width x length [x thickness], count
//! stock: 2x4 96                      # one size = a board (length only)
//! part: Side 11 1/4 x 30  x2 grain   # name, width x length [x thickness], count, flags
//! part: Leg 30 x4 from 2x4           # one size = cut from boards
//! ```
//!
//! The name is everything before the size, so names may hold numbers
//! (`2x4`, `Plywood 3/4`): the size is the first run of words, from the left,
//! that reads as a complete size.

use crate::units::{self, Unit};

/// Biggest count on one line, and parts in all.
const MAX_COUNT: u32 = 1000;
const MAX_PARTS: u32 = 2000;

#[derive(Debug, Clone, PartialEq)]
pub struct Stock {
    pub line: usize,
    pub name: String,
    /// `None` for a board (length only).
    pub width: Option<f64>,
    /// Along the grain; for sheets, the longer side.
    pub length: f64,
    pub thick: Option<f64>,
    /// `None`: as many as needed.
    pub count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub line: usize,
    pub name: String,
    /// `None` for a part cut from boards (length only).
    pub width: Option<f64>,
    /// Along the grain.
    pub length: f64,
    pub thick: Option<f64>,
    pub qty: u32,
    /// Keep the part's length along the stock's length (no rotating).
    pub grain: bool,
    /// `from <name>`: only stock whose name contains this (lower case).
    pub material: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub units: Unit,
    pub kerf: f64,
    pub stock: Vec<Stock>,
    pub parts: Vec<Part>,
}

/// The workspace's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Defaults {
    pub units: Unit,
    /// The kerf setting as typed (`1/8in`, `3mm`); `None` for 1/8 in or 3 mm.
    pub kerf: Option<String>,
}

impl Default for Defaults {
    fn default() -> Self {
        Defaults {
            units: Unit::In,
            kerf: None,
        }
    }
}

enum Key {
    Units,
    Kerf,
    Stock,
    Part,
}

fn key(k: &str) -> Option<Key> {
    Some(match k.trim().to_ascii_lowercase().as_str() {
        "units" | "unit" => Key::Units,
        "kerf" | "blade" => Key::Kerf,
        "stock" | "sheet" | "board" | "have" => Key::Stock,
        "part" | "cut" | "need" => Key::Part,
        _ => return None,
    })
}

/// Drop a `#` or `//` comment: at the start of the line or after a space
/// (so `#2 pine` mid-name is still a comment, but `C#` is not).
fn strip_comment(line: &str) -> &str {
    let mut prev_space = true;
    for (i, c) in line.char_indices() {
        if prev_space && (c == '#' || line[i..].starts_with("//")) {
            return &line[..i];
        }
        prev_space = c.is_whitespace();
    }
    line
}

/// Parse a block. Errors are `line N: …`, every one found.
pub fn parse(src: &str, defaults: &Defaults) -> Result<Doc, Vec<String>> {
    let mut errors = Vec::new();
    let mut lines = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let n = i + 1;
        let text = strip_comment(raw).trim();
        if text.is_empty() {
            continue;
        }
        let Some((k, v)) = text.split_once(':') else {
            errors.push(format!(
                "line {n}: expected 'key: value', like 'part: Shelf 11 x 22 x2'"
            ));
            continue;
        };
        match key(k) {
            Some(k) => lines.push((n, k, v.trim())),
            None => errors.push(format!(
                "line {n}: unknown '{}:', expected units, kerf, stock or part",
                k.trim()
            )),
        }
    }

    // Units first: they apply to the whole block, wherever the line is.
    let mut units = defaults.units;
    for (n, k, v) in &lines {
        if let Key::Units = k {
            match Unit::parse_block(v) {
                Some(u) => units = u,
                None => errors.push(format!("line {n}: units must be in, mm or cm, not '{v}'")),
            }
        }
    }

    // The setting counts only when the block has no `kerf:` line.
    let block_sets_kerf = lines.iter().any(|(_, k, _)| matches!(k, Key::Kerf));
    let mut kerf = match &defaults.kerf {
        Some(k) if !block_sets_kerf => match units::parse_length(k, units) {
            Some(v) if v <= 25.4 => v,
            _ => {
                errors.push(format!(
                    "settings: the default kerf '{k}' isn't a sensible length (try 1/8in or 3mm)"
                ));
                0.0
            }
        },
        _ if units == Unit::In => 3.175,
        _ => 3.0,
    };

    let mut stock = Vec::new();
    let mut parts = Vec::new();
    for (n, k, v) in &lines {
        let n = *n;
        match k {
            Key::Units => {}
            Key::Kerf => match units::parse_length(v, units) {
                Some(k) if k <= 25.4 => kerf = k,
                Some(_) => errors.push(format!("line {n}: a kerf over 1 in / 25 mm looks wrong")),
                None => errors.push(format!(
                    "line {n}: kerf should be a length, like 1/8 or 3mm"
                )),
            },
            Key::Stock => {
                match item(v, units) {
                    Ok(it) => {
                        if it.grain {
                            errors.push(format!("line {n}: 'grain' goes on parts; stock grain runs along its length"));
                        } else if it.material.is_some() {
                            errors.push(format!("line {n}: 'from' goes on parts"));
                        } else {
                            let (width, length, thick) = it.sizes();
                            // Sheets: the longer side is the length (the grain).
                            let (width, length) = match width {
                                Some(w) if w > length => (Some(length), w),
                                w => (w, length),
                            };
                            let name = if it.name.is_empty() {
                                if width.is_some() { "Sheet" } else { "Board" }.to_string()
                            } else {
                                it.name
                            };
                            stock.push(Stock {
                                line: n,
                                name,
                                width,
                                length,
                                thick,
                                count: it.qty,
                            });
                        }
                    }
                    Err(e) => errors.push(format!("line {n}: {e}")),
                }
            }
            Key::Part => match item(v, units) {
                Ok(it) => {
                    let (width, length, thick) = it.sizes();
                    let name = if it.name.is_empty() {
                        format!("Part {}", parts.len() + 1)
                    } else {
                        it.name
                    };
                    parts.push(Part {
                        line: n,
                        name,
                        width,
                        length,
                        thick,
                        qty: it.qty.unwrap_or(1),
                        grain: it.grain,
                        material: it.material.map(|m| m.to_lowercase()),
                    });
                }
                Err(e) => errors.push(format!("line {n}: {e}")),
            },
        }
    }

    for p in &parts {
        if let Some(m) = &p.material {
            if !stock
                .iter()
                .any(|s| s.name.to_lowercase().contains(m.as_str()))
            {
                errors.push(format!("line {}: no stock is named like '{m}'", p.line));
            }
        }
    }
    if errors.is_empty() {
        if stock.is_empty() {
            errors.push("add the stock you have, like 'stock: Plywood 48 x 96 x2'".into());
        }
        if parts.is_empty() {
            errors.push("add the parts you need, like 'part: Shelf 11 1/4 x 22 1/2 x4'".into());
        }
        if parts.iter().map(|p| p.qty).sum::<u32>() > MAX_PARTS {
            errors.push(format!("more than {MAX_PARTS} parts in one block"));
        }
    }
    if errors.is_empty() {
        Ok(Doc {
            units,
            kerf,
            stock,
            parts,
        })
    } else {
        // In line order (a stable sort; errors without a line first).
        errors.sort_by_key(|e| {
            e.strip_prefix("line ")
                .and_then(|r| r.split(':').next())
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0)
        });
        Err(errors)
    }
}

/// A `stock:` or `part:` value.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    name: String,
    /// In mm: 1 to 3 sizes.
    sizes: Vec<f64>,
    qty: Option<u32>,
    grain: bool,
    material: Option<String>,
}

impl Item {
    /// (width, length, thickness)
    fn sizes(&self) -> (Option<f64>, f64, Option<f64>) {
        match self.sizes.as_slice() {
            [l] => (None, *l, None),
            [w, l] => (Some(*w), *l, None),
            [w, l, t, ..] => (Some(*w), *l, Some(*t)),
            [] => unreachable!("item() checks there is a size"),
        }
    }
}

fn starts_like_number(w: &str) -> bool {
    w.starts_with(|c: char| c.is_ascii_digit() || c == '.')
}

/// `name size [count] [flags] [from material]`: the name is the words before
/// the first place, from the left, where the rest reads as a size.
fn item(value: &str, units: Unit) -> Result<Item, String> {
    let words: Vec<&str> = value.split_whitespace().collect();
    if words.is_empty() {
        return Err("empty: give a name and a size, like 'Shelf 11 x 22'".into());
    }
    let mut first_err = None;
    for i in 0..words.len() {
        // A name never holds a lone `x`: `A 10 x 20 30` is a mistake, not
        // the part "A 10 x 20" 30 long.
        if i > 0 && matches!(words[i - 1].to_lowercase().as_str(), "x" | "\u{d7}" | "*") {
            break;
        }
        match spec(&words[i..], units) {
            Ok(mut it) => {
                it.name = words[..i].join(" ");
                return Ok(it);
            }
            Err(e) => {
                if first_err.is_none() && starts_like_number(words[i]) {
                    first_err = Some(e);
                }
            }
        }
    }
    Err(first_err.unwrap_or_else(|| {
        "no size found: write the name first, then the size, like 'Shelf 11 1/4 x 22 x2'".into()
    }))
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num {
        v: f64,
        unit: Option<Unit>,
        int: bool,
        frac: bool,
        text: String,
    },
    Unit(Unit),
    Sep,
    Qty(u32),
    QtyKw,
    PcsKw,
    Word(String),
}

fn is_grain(lw: &str) -> bool {
    matches!(lw, "grain" | "no-rotate" | "norotate" | "fixed")
}

fn count(digits: &str) -> Option<u32> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().or(Some(u32::MAX))
}

/// `x2`, `×2`, `qty:2`, `2pcs`: a count in one word.
fn qty_word(lw: &str) -> Option<u32> {
    if let Some(rest) = lw.strip_prefix('x').or_else(|| lw.strip_prefix('\u{d7}')) {
        return count(rest);
    }
    if let Some(rest) = lw.strip_prefix("qty") {
        let rest = rest.trim_start_matches([':', '=']);
        return count(rest);
    }
    for suffix in ["pieces", "pcs", "pc"] {
        if let Some(rest) = lw.strip_suffix(suffix) {
            return count(rest);
        }
    }
    None
}

fn tokens(words: &[&str]) -> Vec<Tok> {
    let mut out = Vec::new();
    for w in words {
        let lw = w.to_lowercase();
        if matches!(lw.as_str(), "x" | "\u{d7}" | "*" | "by") {
            out.push(Tok::Sep);
        } else if let Some(n) = qty_word(&lw) {
            out.push(Tok::Qty(n));
        } else if matches!(lw.as_str(), "qty" | "qty:" | "count" | "count:") {
            out.push(Tok::QtyKw);
        } else if matches!(lw.as_str(), "pcs" | "pc" | "pieces") {
            out.push(Tok::PcsKw);
        } else if let Some(u) = Unit::parse(&lw) {
            out.push(Tok::Unit(u));
        } else {
            // `24x30`, `48x96x3/4`: sizes joined by x.
            let mut first = true;
            for seg in lw.split(['x', '\u{d7}', '*']) {
                if !first {
                    out.push(Tok::Sep);
                }
                first = false;
                if seg.is_empty() {
                    continue;
                }
                match units::number_with_unit(seg) {
                    Some((v, unit)) => {
                        let num = seg.trim_end_matches(|c: char| !(c.is_ascii_digit() || c == '/'));
                        out.push(Tok::Num {
                            v,
                            unit,
                            int: !num.contains(['.', ',', '/']),
                            frac: num.contains('/') && !num.contains('-'),
                            text: seg.to_string(),
                        })
                    }
                    None => out.push(Tok::Word(seg.to_string())),
                }
            }
        }
    }
    out
}

/// The part of an item after its name.
fn spec(words: &[&str], units: Unit) -> Result<Item, String> {
    // Flags and `from <material>` anywhere after the size.
    let mut grain = false;
    let mut material = None;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let lw = words[i].to_lowercase();
        if is_grain(&lw) {
            grain = true;
            i += 1;
        } else if lw == "from" {
            i += 1;
            let start = i;
            while i < words.len() {
                let l = words[i].to_lowercase();
                if is_grain(&l) || qty_word(&l).is_some() {
                    break;
                }
                i += 1;
            }
            if i == start {
                return Err("'from' needs a stock name after it".into());
            }
            material = Some(words[start..i].join(" "));
        } else {
            rest.push(words[i]);
            i += 1;
        }
    }

    let toks = tokens(&rest);
    let mut sizes: Vec<(f64, Option<Unit>)> = Vec::new();
    let mut i = 0;
    loop {
        let Some(Tok::Num { v, unit, int, .. }) = toks.get(i) else {
            return Err(if sizes.is_empty() {
                "expected a size, like 24 x 30".into()
            } else {
                "expected a size after 'x'".into()
            });
        };
        let (mut v, mut unit) = (*v, *unit);
        i += 1;
        // A mixed number: `22 1/2`.
        if *int && unit.is_none() {
            if let Some(Tok::Num {
                v: f,
                unit: fu,
                frac: true,
                ..
            }) = toks.get(i)
            {
                if *f < 1.0 {
                    v += f;
                    unit = *fu;
                    i += 1;
                }
            }
        }
        if unit.is_none() {
            if let Some(Tok::Unit(u)) = toks.get(i) {
                unit = Some(*u);
                i += 1;
            }
        }
        sizes.push((v, unit));
        if matches!(toks.get(i), Some(Tok::Sep)) {
            i += 1;
        } else {
            break;
        }
    }
    if sizes.len() > 3 {
        return Err("at most three sizes: width x length x thickness".into());
    }

    let mut qty = None;
    let set_qty = |n: u32, qty: &mut Option<u32>| -> Result<(), String> {
        if qty.is_some() {
            return Err("the count is given twice".into());
        }
        if n == 0 {
            return Err("a count of 0".into());
        }
        if n > MAX_COUNT {
            return Err(format!("a count over {MAX_COUNT}"));
        }
        *qty = Some(n);
        Ok(())
    };
    while i < toks.len() {
        match &toks[i] {
            Tok::Qty(n) => set_qty(*n, &mut qty)?,
            Tok::QtyKw => match toks.get(i + 1) {
                Some(Tok::Num {
                    text,
                    int: true,
                    unit: None,
                    ..
                }) => {
                    set_qty(count(text).unwrap_or(0), &mut qty)?;
                    i += 1;
                }
                _ => return Err("'qty' needs a whole number after it".into()),
            },
            Tok::Num {
                text, int, unit, ..
            } => {
                if *int && unit.is_none() && matches!(toks.get(i + 1), Some(Tok::PcsKw)) {
                    set_qty(count(text).unwrap_or(0), &mut qty)?;
                    i += 1;
                } else {
                    return Err(format!(
                        "unexpected '{text}': join sizes with x (24 x 30), write the count as x2"
                    ));
                }
            }
            Tok::Word(w) => return Err(format!("unexpected '{w}' after the size")),
            Tok::Sep => return Err("expected a size after 'x'".into()),
            Tok::Unit(u) => return Err(format!("'{}' without a number", u.label())),
            Tok::PcsKw => return Err("'pcs' needs a number before it".into()),
        }
        i += 1;
    }

    // Sizes without a unit take the unit written after the last size
    // (`48 x 96 in`), or the block's.
    let last = sizes.last().and_then(|s| s.1);
    let mut mm = Vec::new();
    for (v, u) in sizes {
        let v = v * u.or(last).unwrap_or(units).mm();
        if v <= 0.0 {
            return Err("sizes must be more than 0".into());
        }
        mm.push(v);
    }
    Ok(Item {
        name: String::new(),
        sizes: mm,
        qty,
        grain,
        material,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn doc(src: &str) -> Doc {
        parse(src, &Defaults::default()).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn errs(src: &str) -> Vec<String> {
        parse(src, &Defaults::default()).unwrap_err()
    }

    const IN: f64 = 25.4;

    #[test]
    fn the_example_block() {
        let d = doc("units: in\nkerf: 1/8\n\
             stock: Plywood 48 x 96 x 3/4 x2   # sheets\n\
             stock: 2x4 96 x6\n\
             part: Side 11 1/4 x 30 x2 grain\n\
             part: Shelf 22.5 x 11.25 x4\n\
             part: Leg 30 x4 from 2x4\n");
        assert_eq!(d.units, Unit::In);
        assert!(close(d.kerf, 3.175));
        assert_eq!(d.stock.len(), 2);
        let ply = &d.stock[0];
        assert_eq!(ply.name, "Plywood");
        assert!(close(ply.width.unwrap(), 48.0 * IN) && close(ply.length, 96.0 * IN));
        assert!(close(ply.thick.unwrap(), 0.75 * IN));
        assert_eq!(ply.count, Some(2));
        let stud = &d.stock[1];
        assert_eq!(
            (stud.name.as_str(), stud.width, stud.count),
            ("2x4", None, Some(6))
        );
        let side = &d.parts[0];
        assert_eq!(
            (side.name.as_str(), side.qty, side.grain),
            ("Side", 2, true)
        );
        assert!(close(side.width.unwrap(), 11.25 * IN) && close(side.length, 30.0 * IN));
        let leg = &d.parts[2];
        assert_eq!(
            (leg.name.as_str(), leg.width, leg.material.as_deref()),
            ("Leg", None, Some("2x4"))
        );
    }

    #[test]
    fn fractions_and_decimals() {
        let d =
            doc("stock: S 48 x 96\npart: A 1-1/2 x 3/4\npart: B 22 1/2 x 11,25\npart: C .5 x 10");
        let p = &d.parts;
        assert!(close(p[0].width.unwrap(), 1.5 * IN) && close(p[0].length, 0.75 * IN));
        assert!(close(p[1].width.unwrap(), 22.5 * IN) && close(p[1].length, 11.25 * IN));
        assert!(close(p[2].width.unwrap(), 0.5 * IN));
    }

    #[test]
    fn units_everywhere() {
        let d = doc(
            "units: mm\nkerf: 1/8 in\nstock: Ply 1220 x 2440 x 18\nstock: Oak 8' x2\n\
                     part: A 60cm x 400\npart: B 24in x 30in\npart: C 10 x 20 cm",
        );
        assert_eq!(d.units, Unit::Mm);
        assert!(close(d.kerf, 3.175));
        assert!(close(d.stock[0].length, 2440.0) && close(d.stock[0].thick.unwrap(), 18.0));
        assert!(close(d.stock[1].length, 8.0 * 304.8));
        assert!(close(d.parts[0].width.unwrap(), 600.0) && close(d.parts[0].length, 400.0));
        assert!(close(d.parts[1].width.unwrap(), 24.0 * IN));
        // A unit after the last size covers the others.
        assert!(close(d.parts[2].width.unwrap(), 100.0) && close(d.parts[2].length, 200.0));
        // `units:` applies even when it comes last.
        let d = doc("stock: S 100 x 200\npart: P 10 x 20\nunits: cm");
        assert!(close(d.stock[0].width.unwrap(), 1000.0));
    }

    #[test]
    fn defaults_from_settings() {
        let d = parse(
            "stock: S 1000\npart: P 100",
            &Defaults {
                units: Unit::Mm,
                kerf: None,
            },
        )
        .unwrap();
        assert!(close(d.kerf, 3.0) && close(d.stock[0].length, 1000.0));
        let d = parse(
            "stock: S 1000\npart: P 100",
            &Defaults {
                units: Unit::Mm,
                kerf: Some("2.5".into()),
            },
        )
        .unwrap();
        assert!(close(d.kerf, 2.5));
        let e = parse(
            "stock: S 1000\npart: P 100",
            &Defaults {
                units: Unit::In,
                kerf: Some("thin".into()),
            },
        )
        .unwrap_err();
        assert!(e[0].starts_with("settings:"), "{e:?}");
        // A kerf line in the block wins over a bad setting.
        let d = parse(
            "kerf: 1/16\nstock: S 1000\npart: P 100",
            &Defaults {
                units: Unit::In,
                kerf: Some("thin".into()),
            },
        )
        .unwrap();
        assert!(close(d.kerf, 25.4 / 16.0));
    }

    #[test]
    fn comments_and_aliases() {
        let d = doc("# my bookshelf\n\n  SHEET: Birch ply 3/4 48x96  // the good stuff\nboard: 1x6 72 qty 3\n\
                     cut: Top 12 x 36 # comment\nneed: Slat 20 4 pcs\npart: C# 3 x 4 2pcs");
        assert_eq!(d.stock[0].name, "Birch ply 3/4");
        assert!(close(d.stock[0].width.unwrap(), 48.0 * IN));
        assert_eq!(
            (d.stock[1].name.as_str(), d.stock[1].count),
            ("1x6", Some(3))
        );
        assert_eq!(d.parts[1].qty, 4);
        assert_eq!((d.parts[2].name.as_str(), d.parts[2].qty), ("C#", 2));
    }

    #[test]
    fn names_with_numbers() {
        let d = doc("stock: Stud 45x90 2400 x6\nstock: Plywood 3/4 4' x 8'\npart: Leg 2x4 30 x4\npart: Shelf 2 22 x 11");
        assert_eq!(d.stock[0].name, "Stud 45x90");
        assert!(close(d.stock[0].length, 2400.0 * IN));
        assert_eq!(d.stock[1].name, "Plywood 3/4");
        assert!(close(d.stock[1].length, 96.0 * IN));
        assert_eq!(d.parts[0].name, "Leg 2x4");
        assert_eq!(d.parts[1].name, "Shelf 2");
        // Forgiving names: a missing x reads as a name that ends in a number.
        let d = doc("stock: S 96\npart: A 10 20");
        assert_eq!((d.parts[0].name.as_str(), d.parts[0].width), ("A 10", None));
    }

    #[test]
    fn sheets_put_the_long_side_along_the_grain() {
        let d = doc("stock: S 96 x 48\npart: P 30 x 10");
        assert!(close(d.stock[0].width.unwrap(), 48.0 * IN) && close(d.stock[0].length, 96.0 * IN));
        // Parts stay as written: the second size runs along the grain.
        assert!(close(d.parts[0].width.unwrap(), 30.0 * IN));
    }

    #[test]
    fn unnamed_items_and_unlimited_stock() {
        let d = doc("stock: 48 x 96\nstock: 96\npart: 10 x 20");
        assert_eq!(
            (d.stock[0].name.as_str(), d.stock[0].count),
            ("Sheet", None)
        );
        assert_eq!(d.stock[1].name, "Board");
        assert_eq!((d.parts[0].name.as_str(), d.parts[0].qty), ("Part 1", 1));
    }

    #[test]
    fn errors_have_line_numbers() {
        let e = errs("units: furlongs\nstock: Ply 48 x 96\nshelf 10 x 20\ncolour: red\npart: Shelf 10 x\npart: A 10 x 20 x 3 x 4");
        assert_eq!(e[0], "line 1: units must be in, mm or cm, not 'furlongs'");
        assert_eq!(
            e[1],
            "line 3: expected 'key: value', like 'part: Shelf 11 x 22 x2'"
        );
        assert!(e[2].starts_with("line 4: unknown 'colour:'"), "{e:?}");
        assert_eq!(e[3], "line 5: expected a size after 'x'");
        assert_eq!(
            e[4],
            "line 6: at most three sizes: width x length x thickness"
        );
    }

    #[test]
    fn more_errors() {
        let one = |s: &str| errs(&format!("stock: Ply 48 x 96\n{s}"))[0].clone();
        assert_eq!(one("part: Shelf"), "line 2: no size found: write the name first, then the size, like 'Shelf 11 1/4 x 22 x2'");
        assert_eq!(
            one("part: A 10 x 20 x2 x3"),
            "line 2: the count is given twice"
        );
        assert_eq!(one("part: A 10 x 20 x0"), "line 2: a count of 0");
        assert_eq!(one("part: A 10 x 20 x5000"), "line 2: a count over 1000");
        assert_eq!(
            one("part: A 10 x 20 30"),
            "line 2: unexpected '30': join sizes with x (24 x 30), write the count as x2"
        );
        assert_eq!(
            one("part: A 10 x 20 maple"),
            "line 2: unexpected 'maple' after the size"
        );
        assert_eq!(one("part: A 0 x 20"), "line 2: sizes must be more than 0");
        assert_eq!(
            one("part: A 10 x 20 from"),
            "line 2: 'from' needs a stock name after it"
        );
        assert_eq!(
            one("part: A 10 x 20 from oak"),
            "line 2: no stock is named like 'oak'"
        );
        assert_eq!(
            one("kerf: wide"),
            "line 2: kerf should be a length, like 1/8 or 3mm"
        );
        assert_eq!(
            one("kerf: 2"),
            "line 2: a kerf over 1 in / 25 mm looks wrong"
        );
        assert_eq!(
            one("stock: Oak 96 grain"),
            "line 2: 'grain' goes on parts; stock grain runs along its length"
        );
        assert_eq!(
            errs("stock: S 10 x 20"),
            vec!["add the parts you need, like 'part: Shelf 11 1/4 x 22 1/2 x4'"]
        );
        assert_eq!(
            errs("part: S 10 x 20"),
            vec!["add the stock you have, like 'stock: Plywood 48 x 96 x2'"]
        );
        let many =
            errs("stock: S 10 x 20\npart: A 1 x 1 x1000\npart: B 1 x 1 x1000\npart: C 1 x 1 x1");
        assert_eq!(many, vec!["more than 2000 parts in one block"]);
    }

    #[test]
    fn grain_flags_and_from() {
        let d = doc("stock: Oak board 6 x 96\nstock: Ply 48 x 96\n\
                     part: A 5 x 20 no-rotate from oak x3\npart: B 5 x 20 x2 fixed");
        assert!(d.parts[0].grain && d.parts[1].grain);
        assert_eq!(d.parts[0].material.as_deref(), Some("oak"));
        assert_eq!(d.parts[0].qty, 3);
    }
}
