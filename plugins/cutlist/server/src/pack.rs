//! Working out the cuts.
//!
//! Sheets: a guillotine packer (every cut runs edge to edge of the piece it
//! splits, as on a table or panel saw). Parts go largest first into the best
//! free rectangle across every sheet already started, and a new sheet is
//! started only when none has room. Parts turn 90° unless they say `grain`.
//! "Best" and how a free rectangle is split vary: the packer runs with each
//! combination of fit rule (short side, long side, area), split rule
//! (shorter or longer leftover side) and sort order (area or longest side),
//! and keeps the layout that places the most parts on the fewest sheets.
//!
//! Boards: best-fit decreasing: longest first, into the started board it
//! fills the most.
//!
//! The kerf: every part takes its size plus one kerf, and every piece of
//! stock gets one kerf extra, so parts at the far edge need no cut after them.
//! Coordinates: `x` along the stock's length, `y` across its width.

use crate::parse::{Doc, Part, Stock};

const EPS: f64 = 1e-6;
/// Thicknesses this close (mm) are the same.
const THICK_TOL: f64 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A part on a piece of stock, in real sizes: `w` along the stock's length,
/// `h` across it (0 for boards).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub part: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub rotated: bool,
}

/// One piece of stock that gets cut.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub stock: usize,
    pub placed: Vec<Placed>,
    /// What's left over, in real sizes (for boards `h` is 0).
    pub offcuts: Vec<Rect>,
    /// Free rectangles with the kerf added (sheets), or the length used so
    /// far with kerfs (boards, in `free[0].x`).
    free: Vec<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Unplaced {
    pub part: usize,
    pub count: u32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub pieces: Vec<Piece>,
    pub unplaced: Vec<Unplaced>,
}

impl Layout {
    /// How many pieces of `stock` are used.
    pub fn used(&self, stock: usize) -> usize {
        self.pieces.iter().filter(|p| p.stock == stock).count()
    }
}

fn compatible(p: &Part, s: &Stock) -> bool {
    p.width.is_some() == s.width.is_some()
        && p.material
            .as_ref()
            .is_none_or(|m| s.name.to_lowercase().contains(m.as_str()))
        && match (p.thick, s.thick) {
            (Some(a), Some(b)) => (a - b).abs() <= THICK_TOL,
            _ => true,
        }
}

/// The part's extents (along the length, across) for each way it may lie.
fn orientations(p: &Part) -> Vec<(f64, f64, bool)> {
    let w = p.width.unwrap_or(0.0);
    let mut o = vec![(p.length, w, false)];
    if !p.grain && (w - p.length).abs() > EPS {
        o.push((w, p.length, true));
    }
    o
}

fn fits_empty(p: &Part, s: &Stock) -> bool {
    match s.width {
        None => p.length <= s.length + EPS,
        Some(sw) => orientations(p)
            .iter()
            .any(|&(a, b, _)| a <= s.length + EPS && b <= sw + EPS),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    ShortSide,
    LongSide,
    Area,
}

#[derive(Debug, Clone, Copy)]
struct Strategy {
    fit: Fit,
    split_shorter: bool,
    by_side: bool,
}

/// Above this many parts, only the first strategy runs (fuel).
const MANY_PARTS: usize = 600;

pub fn pack(doc: &Doc) -> Layout {
    let total: usize = doc.parts.iter().map(|p| p.qty as usize).sum();
    let mut best: Option<(Layout, (usize, usize, f64, f64))> = None;
    for fit in [Fit::ShortSide, Fit::LongSide, Fit::Area] {
        for split_shorter in [true, false] {
            for by_side in [false, true] {
                let layout = pack_with(
                    doc,
                    Strategy {
                        fit,
                        split_shorter,
                        by_side,
                    },
                );
                let key = score(doc, &layout);
                if best.as_ref().is_none_or(|(_, b)| key_lt(key, *b)) {
                    best = Some((layout, key));
                }
                if total > MANY_PARTS {
                    return best.map(|b| b.0).unwrap_or_default();
                }
            }
        }
    }
    best.map(|b| b.0).unwrap_or_default()
}

/// Lower is better: parts left out, pieces used, stock used, then the
/// biggest offcut (bigger is better, so negated).
fn score(doc: &Doc, l: &Layout) -> (usize, usize, f64, f64) {
    let unplaced = l.unplaced.iter().map(|u| u.count as usize).sum();
    let stock: f64 = l
        .pieces
        .iter()
        .map(|p| {
            let s = &doc.stock[p.stock];
            s.length * s.width.unwrap_or(1.0)
        })
        .sum();
    let biggest = l
        .pieces
        .iter()
        .flat_map(|p| p.offcuts.iter())
        .map(|r| if r.h > 0.0 { r.w * r.h } else { r.w })
        .fold(0.0, f64::max);
    (unplaced, l.pieces.len(), stock, -biggest)
}

fn key_lt(a: (usize, usize, f64, f64), b: (usize, usize, f64, f64)) -> bool {
    (a.0, a.1)
        .cmp(&(b.0, b.1))
        .then(a.2.total_cmp(&b.2))
        .then(a.3.total_cmp(&b.3))
        .is_lt()
}

fn pack_with(doc: &Doc, st: Strategy) -> Layout {
    let k = doc.kerf;
    let mut layout = Layout::default();
    let mut instances: Vec<usize> = Vec::new();
    for (i, p) in doc.parts.iter().enumerate() {
        instances.extend(std::iter::repeat_n(i, p.qty as usize));
    }
    // Largest first: area (sheets) or length (boards), and the longer side.
    let key = |i: &usize| {
        let p = &doc.parts[*i];
        let w = p.width.unwrap_or(1.0);
        let (area, side) = (p.length * w, p.length.max(w));
        if st.by_side {
            (side, area)
        } else {
            (area, side)
        }
    };
    instances.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        kb.0.total_cmp(&ka.0)
            .then(kb.1.total_cmp(&ka.1))
            .then(a.cmp(b))
    });

    let mut failed: Vec<(usize, String)> = Vec::new();
    for &pi in &instances {
        let part = &doc.parts[pi];
        let placed = if part.width.is_some() {
            place_on_sheets(doc, &mut layout, pi, k, st)
        } else {
            place_on_boards(doc, &mut layout, pi, k)
        };
        if !placed {
            failed.push((pi, reason(doc, part)));
        }
    }

    for piece in &mut layout.pieces {
        let s = &doc.stock[piece.stock];
        piece.offcuts = match s.width {
            Some(_) => piece
                .free
                .iter()
                .map(|r| Rect {
                    x: r.x,
                    y: r.y,
                    w: r.w - k,
                    h: r.h - k,
                })
                .filter(|r| r.w > EPS && r.h > EPS)
                .collect(),
            None => {
                let used = piece.free[0].x;
                let left = s.length - used;
                if left > EPS {
                    vec![Rect {
                        x: used,
                        y: 0.0,
                        w: left,
                        h: 0.0,
                    }]
                } else {
                    vec![]
                }
            }
        };
        piece
            .placed
            .sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    }

    // Group the parts that didn't fit by part and reason, in block order.
    failed.sort_by_key(|f| f.0);
    for (pi, reason) in failed {
        match layout.unplaced.last_mut() {
            Some(u) if u.part == pi && u.reason == reason => u.count += 1,
            _ => layout.unplaced.push(Unplaced {
                part: pi,
                count: 1,
                reason,
            }),
        }
    }
    layout
}

/// A new piece of the first stock (in block order) that is compatible, has
/// some left and is big enough.
fn new_piece(doc: &Doc, layout: &mut Layout, part: &Part, k: f64) -> Option<usize> {
    let si = doc.stock.iter().enumerate().position(|(si, s)| {
        compatible(part, s)
            && fits_empty(part, s)
            && s.count.is_none_or(|c| layout.used(si) < c as usize)
    })?;
    let s = &doc.stock[si];
    let free = match s.width {
        Some(w) => vec![Rect {
            x: 0.0,
            y: 0.0,
            w: s.length + k,
            h: w + k,
        }],
        None => vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        }],
    };
    layout.pieces.push(Piece {
        stock: si,
        placed: Vec::new(),
        offcuts: Vec::new(),
        free,
    });
    Some(layout.pieces.len() - 1)
}

/// Where a part could go on a sheet: the free rectangle, its extents as it
/// would lie, and how good the spot is (lower is better).
#[derive(Clone, Copy)]
struct Spot {
    piece: usize,
    free: usize,
    a: f64,
    b: f64,
    rot: bool,
    score: (f64, f64),
}

fn place_on_sheets(doc: &Doc, layout: &mut Layout, pi: usize, k: f64, st: Strategy) -> bool {
    let part = &doc.parts[pi];
    let best_in = |idx: usize, piece: &Piece| -> Option<Spot> {
        let mut best: Option<Spot> = None;
        for (fi, fr) in piece.free.iter().enumerate() {
            for (a, b, rot) in orientations(part) {
                let (lw, lh) = (fr.w - (a + k), fr.h - (b + k));
                if lw < -EPS || lh < -EPS {
                    continue;
                }
                let score = match st.fit {
                    Fit::ShortSide => (lw.min(lh), lw.max(lh)),
                    Fit::LongSide => (lw.max(lh), lw.min(lh)),
                    Fit::Area => (fr.w * fr.h - (a + k) * (b + k), lw.min(lh)),
                };
                if best.is_none_or(|bst| score < bst.score) {
                    best = Some(Spot {
                        piece: idx,
                        free: fi,
                        a,
                        b,
                        rot,
                        score,
                    });
                }
            }
        }
        best
    };
    let mut best: Option<Spot> = None;
    for (idx, piece) in layout.pieces.iter().enumerate() {
        if doc.stock[piece.stock].width.is_none() || !compatible(part, &doc.stock[piece.stock]) {
            continue;
        }
        if let Some(spot) = best_in(idx, piece) {
            if best.is_none_or(|bst| spot.score < bst.score) {
                best = Some(spot);
            }
        }
    }
    let spot = match best {
        Some(spot) => spot,
        None => {
            let Some(idx) = new_piece(doc, layout, part, k) else {
                return false;
            };
            match best_in(idx, &layout.pieces[idx]) {
                Some(spot) => spot,
                None => return false, // can't happen: fits_empty checked it
            }
        }
    };
    let Spot {
        piece: idx,
        free: fi,
        a,
        b,
        rot,
        ..
    } = spot;
    let piece = &mut layout.pieces[idx];
    let fr = piece.free.remove(fi);
    piece.placed.push(Placed {
        part: pi,
        x: fr.x,
        y: fr.y,
        w: a,
        h: b,
        rotated: rot,
    });
    let (pw, ph) = (a + k, b + k);
    let (lw, lh) = (fr.w - pw, fr.h - ph);
    // Split along the shorter (or longer) leftover side.
    let (right, below) = if (lw <= lh) == st.split_shorter {
        (
            Rect {
                x: fr.x + pw,
                y: fr.y,
                w: lw,
                h: ph,
            },
            Rect {
                x: fr.x,
                y: fr.y + ph,
                w: fr.w,
                h: lh,
            },
        )
    } else {
        (
            Rect {
                x: fr.x + pw,
                y: fr.y,
                w: lw,
                h: fr.h,
            },
            Rect {
                x: fr.x,
                y: fr.y + ph,
                w: pw,
                h: lh,
            },
        )
    };
    for r in [right, below] {
        if r.w > k + EPS && r.h > k + EPS {
            piece.free.push(r);
        }
    }
    true
}

fn place_on_boards(doc: &Doc, layout: &mut Layout, pi: usize, k: f64) -> bool {
    let part = &doc.parts[pi];
    let need = part.length + k;
    let mut best: Option<(usize, f64)> = None;
    for (idx, piece) in layout.pieces.iter().enumerate() {
        let s = &doc.stock[piece.stock];
        if s.width.is_some() || !compatible(part, s) {
            continue;
        }
        let left = s.length + k - piece.free[0].x - need;
        if left >= -EPS && best.is_none_or(|b| left < b.1) {
            best = Some((idx, left));
        }
    }
    let idx = match best {
        Some((idx, _)) => idx,
        None => match new_piece(doc, layout, part, k) {
            Some(idx) => idx,
            None => return false,
        },
    };
    let piece = &mut layout.pieces[idx];
    let x = piece.free[0].x;
    piece.placed.push(Placed {
        part: pi,
        x,
        y: 0.0,
        w: part.length,
        h: 0.0,
        rotated: false,
    });
    piece.free[0].x += need;
    true
}

/// Why a part couldn't be placed.
fn reason(doc: &Doc, part: &Part) -> String {
    let kind = if part.width.is_some() {
        "sheet"
    } else {
        "board"
    };
    let same_kind: Vec<&Stock> = doc
        .stock
        .iter()
        .filter(|s| s.width.is_some() == part.width.is_some())
        .collect();
    if same_kind.is_empty() {
        return if part.width.is_some() {
            "no sheet stock (a part with two sizes is cut from sheets)".into()
        } else {
            "no board stock (a part with one size is cut from boards)".into()
        };
    }
    let matching: Vec<(usize, &Stock)> = doc
        .stock
        .iter()
        .enumerate()
        .filter(|(_, s)| compatible(part, s))
        .collect();
    if matching.is_empty() {
        if let Some(m) = &part.material {
            return format!("no {kind} stock is named like '{m}'");
        }
        if let Some(t) = part.thick {
            let t_txt = crate::units::format(t, doc.units);
            let looks_like_count = t_txt.parse::<u32>().is_ok_and(|n| n >= 2);
            let unit = doc.units.label();
            return if looks_like_count {
                format!("no {kind} stock is {t_txt} {unit} thick (for a count, write x{t_txt} with no space)")
            } else {
                format!("no {kind} stock is {t_txt} {unit} thick")
            };
        }
        return format!("no matching {kind} stock");
    }
    if !matching.iter().any(|(_, s)| fits_empty(part, s)) {
        let turned = Part {
            grain: false,
            ..part.clone()
        };
        if part.grain && matching.iter().any(|(_, s)| fits_empty(&turned, s)) {
            return "fits only across the grain".into();
        }
        return format!("bigger than any matching {kind}");
    }
    "ran out of stock".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse, Defaults};
    use crate::units::Unit;

    fn layout(src: &str) -> (Doc, Layout) {
        let doc = parse(
            src,
            &Defaults {
                units: Unit::Mm,
                kerf: Some("0".into()),
            },
        )
        .unwrap();
        let l = pack(&doc);
        check(&doc, &l);
        (doc, l)
    }

    /// No part leaves its stock, and no two parts (with kerf) overlap.
    fn check(doc: &Doc, l: &Layout) {
        let k = doc.kerf;
        for piece in &l.pieces {
            let s = &doc.stock[piece.stock];
            let sw = s.width.unwrap_or(0.0);
            for (i, a) in piece.placed.iter().enumerate() {
                assert!(
                    a.x >= -EPS && a.x + a.w <= s.length + EPS,
                    "{a:?} off {s:?}"
                );
                assert!(a.y >= -EPS && a.y + a.h <= sw + EPS, "{a:?} off {s:?}");
                for b in &piece.placed[i + 1..] {
                    let apart = a.x + a.w + k <= b.x + EPS
                        || b.x + b.w + k <= a.x + EPS
                        || (s.width.is_some()
                            && (a.y + a.h + k <= b.y + EPS || b.y + b.h + k <= a.y + EPS));
                    assert!(apart, "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    fn placed(l: &Layout) -> usize {
        l.pieces.iter().map(|p| p.placed.len()).sum()
    }

    #[test]
    fn exact_fit_with_no_kerf() {
        let (_, l) = layout("stock: S 100 x 200 x1\npart: P 50 x 100 x4");
        assert_eq!((l.pieces.len(), placed(&l)), (1, 4));
        assert!(l.unplaced.is_empty());
        assert!(l.pieces[0].offcuts.is_empty(), "{:?}", l.pieces[0].offcuts);
    }

    #[test]
    fn kerf_costs_room() {
        // Four 50 x 100 parts fill 100 x 200 exactly, but with a 3 mm kerf
        // only three fit (turned, side by side: 3 x 53 <= 203).
        let (_, l) = layout("kerf: 3\nstock: S 100 x 200 x1\npart: P 50 x 100 x4");
        assert_eq!(placed(&l), 3);
        assert_eq!(
            l.unplaced,
            vec![Unplaced {
                part: 0,
                count: 1,
                reason: "ran out of stock".into()
            }]
        );
        // With room for the kerfs, all four fit.
        let (_, l) = layout("kerf: 3\nstock: S 103 x 203 x1\npart: P 50 x 100 x4");
        assert_eq!(placed(&l), 4);
        // Boards: 3 x 100 + 2 kerfs = 306 fits 306, not 305.
        let (_, l) = layout("kerf: 3\nstock: B 306 x1\npart: P 100 x3");
        assert_eq!(placed(&l), 3);
        let (_, l) = layout("kerf: 3\nstock: B 305 x1\npart: P 100 x3");
        assert_eq!(placed(&l), 2);
    }

    #[test]
    fn parts_turn_to_fit() {
        // A 90 x 40 part on a 50 x 100 sheet fits only turned.
        let (_, l) = layout("stock: S 50 x 100\npart: P 90 x 40");
        assert_eq!(placed(&l), 1);
        let p = l.pieces[0].placed[0];
        assert!(p.rotated && (p.w - 90.0).abs() < EPS && (p.h - 40.0).abs() < EPS);
    }

    #[test]
    fn grain_locks_the_direction() {
        let (_, l) = layout("stock: S 50 x 100\npart: P 90 x 40 grain");
        assert_eq!(placed(&l), 0);
        assert_eq!(l.unplaced[0].reason, "fits only across the grain");
        // Along the grain it's fine, and never turned.
        let (_, l) =
            layout("stock: S 50 x 100\npart: P 40 x 90 grain x1\npart: Q 10 x 45 grain x2");
        assert_eq!(placed(&l), 3);
        assert!(l.pieces[0].placed.iter().all(|p| !p.rotated));
    }

    #[test]
    fn overflow_is_reported() {
        let (_, l) = layout(
            "stock: S 100 x 100 x2\npart: P 60 x 60 x3\npart: Big 200 x 10\npart: Tiny 10 x2",
        );
        assert_eq!(l.pieces.len(), 2);
        assert_eq!(
            l.unplaced,
            vec![
                Unplaced {
                    part: 0,
                    count: 1,
                    reason: "ran out of stock".into()
                },
                Unplaced {
                    part: 1,
                    count: 1,
                    reason: "bigger than any matching sheet".into()
                },
                Unplaced {
                    part: 2,
                    count: 2,
                    reason: "no board stock (a part with one size is cut from boards)".into()
                },
            ]
        );
    }

    #[test]
    fn unlimited_stock_uses_as_many_as_needed() {
        let (_, l) = layout("stock: S 100 x 100\npart: P 60 x 60 x5");
        assert_eq!((l.pieces.len(), placed(&l)), (5, 5));
    }

    #[test]
    fn small_parts_fill_gaps_in_started_sheets() {
        let (_, l) = layout("stock: S 100 x 100\npart: Big 70 x 100\npart: Small 30 x 30 x3");
        assert_eq!(l.pieces.len(), 1);
        assert_eq!(placed(&l), 4);
    }

    #[test]
    fn boards_best_fit_decreasing() {
        // 60+40 and 70+30 pair up into two 100 boards.
        let (_, l) = layout("stock: B 100\npart: A 60\npart: B 40\npart: C 70\npart: D 30");
        assert_eq!(l.pieces.len(), 2);
        assert!(l.pieces.iter().all(|p| p.offcuts.is_empty()));
        // Offcut is what's left after the last cut.
        let (_, l) = layout("kerf: 2\nstock: B 100\npart: A 40");
        assert_eq!(
            l.pieces[0].offcuts,
            vec![Rect {
                x: 42.0,
                y: 0.0,
                w: 58.0,
                h: 0.0
            }]
        );
    }

    #[test]
    fn thickness_and_from_pick_the_stock() {
        let (doc, l) = layout(
            "stock: Ply18 1000 x 1000 x 18\nstock: Ply12 1000 x 1000 x 12\nstock: Oak 2000\nstock: Pine 2000\n\
             part: Side 100 x 100 x 12\npart: Leg 500 from pine\npart: Odd 10 x 10 x 5.5\npart: Two 10 x 10 x 2",
        );
        let stock_of = |part: usize| {
            l.pieces
                .iter()
                .find(|p| p.placed.iter().any(|pl| pl.part == part))
                .map(|p| doc.stock[p.stock].name.as_str())
        };
        assert_eq!(stock_of(0), Some("Ply12"));
        assert_eq!(stock_of(1), Some("Pine"));
        assert_eq!(l.unplaced[0].reason, "no sheet stock is 5.5 mm thick");
        assert_eq!(
            l.unplaced[1].reason,
            "no sheet stock is 2 mm thick (for a count, write x2 with no space)"
        );
    }

    #[test]
    fn offcuts_cover_the_rest() {
        let (_, l) = layout("kerf: 2\nstock: S 100 x 200\npart: P 50 x 80");
        let p = &l.pieces[0];
        let parts: f64 = p.placed.iter().map(|r| r.w * r.h).sum();
        let offcuts: f64 = p.offcuts.iter().map(|r| r.w * r.h).sum();
        // Sheet = parts + offcuts + the kerf strips between them.
        assert!(parts + offcuts < 100.0 * 200.0 && parts + offcuts > 100.0 * 200.0 - 2.0 * 300.0);
    }

    #[test]
    fn many_mixed_parts_never_overlap() {
        let mut src = String::from("kerf: 3\nstock: Ply 1220 x 2440 x 3\nstock: Stud 2400\n");
        for i in 0..30 {
            src.push_str(&format!(
                "part: P{i} {} x {} x2\n",
                50 + (i * 37) % 400,
                80 + (i * 53) % 700
            ));
            src.push_str(&format!("part: L{i} {}\n", 100 + (i * 71) % 900));
        }
        let (_, l) = layout(&src);
        assert_eq!(placed(&l), 90);
        assert!(l.unplaced.is_empty());
    }
}
