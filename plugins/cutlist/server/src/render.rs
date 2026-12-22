//! Drawing the layout: one SVG per piece of stock, then a summary, as one
//! piece of HTML placed inline in the note. Colours come from `currentColor`
//! and the app's theme variables (with fallbacks), so it reads in light and
//! dark themes. Every name from the note goes through `escape`.

use crate::pack::{Layout, Piece, Placed, Rect};
use crate::parse::{Doc, Part, Stock};
use crate::units::format;
use hnotes_plugin::ui::escape;
use std::fmt::Write;

/// Drawing width of the longest stock, in px.
const MAX_W: f64 = 640.0;
const PAD: f64 = 2.0;
const BOARD_H: f64 = 34.0;

const PART_STYLE: &str = "fill:var(--color-success, currentColor);fill-opacity:0.2;\
stroke:var(--color-text-primary, currentColor);stroke-width:1";
const OFFCUT_STYLE: &str = "fill:var(--color-text-secondary, currentColor);fill-opacity:0.05;\
stroke:var(--color-text-secondary, currentColor);stroke-width:0.75;stroke-dasharray:3 2";
const HATCH_STYLE: &str = "fill:none;stroke:var(--color-text-secondary, currentColor);stroke-opacity:0.35;stroke-width:0.75";
/// Gap between hatch lines, px.
const HATCH: f64 = 8.0;
const STOCK_STYLE: &str =
    "fill:none;stroke:var(--color-text-primary, currentColor);stroke-width:1.5";
const TEXT: &str =
    "fill:var(--color-text-primary, currentColor);font-family:var(--font-sans, sans-serif)";
const TEXT2: &str =
    "fill:var(--color-text-secondary, currentColor);font-family:var(--font-sans, sans-serif)";
const CELL: &str = "padding:2px 10px 2px 0;border-bottom:1px solid var(--color-border-primary, currentColor);text-align:left";

fn len(doc: &Doc, mm: f64) -> String {
    format(mm, doc.units)
}

/// `11 1/4 × 30` (and `× 3/4` with the thickness when asked).
fn part_size(doc: &Doc, p: &Part, thick: bool) -> String {
    let mut s = match p.width {
        Some(w) => format!("{} \u{d7} {}", len(doc, w), len(doc, p.length)),
        None => len(doc, p.length),
    };
    if let (true, Some(t)) = (thick, p.thick) {
        let _ = write!(s, " \u{d7} {}", len(doc, t));
    }
    s
}

fn stock_size(doc: &Doc, s: &Stock) -> String {
    let mut out = match s.width {
        Some(w) => format!("{} \u{d7} {}", len(doc, w), len(doc, s.length)),
        None => len(doc, s.length),
    };
    if let Some(t) = s.thick {
        let _ = write!(out, " \u{d7} {}", len(doc, t));
    }
    out
}

/// Roughly how wide `text` is at `size` px in a sans font.
fn text_w(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * size * 0.56
}

fn n(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// Label a rectangle with up to two lines, turning the text if the box is
/// tall and narrow, shrinking it, or leaving it out when nothing fits (the
/// `<title>` still has it).
fn label(out: &mut String, r: (f64, f64, f64, f64), lines: &[&str], style: &str) -> bool {
    let (x, y, w, h) = r;
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    for size in [12.0, 10.0, 8.5] {
        let line_h = size * 1.2;
        let widest = |ls: &[&str]| ls.iter().map(|l| text_w(l, size)).fold(0.0, f64::max);
        let candidates: [&[&str]; 2] = [lines, &lines[..1]];
        for ls in candidates {
            let (tw, th) = (widest(ls) + 6.0, ls.len() as f64 * line_h + 2.0);
            let turn = if tw <= w && th <= h {
                false
            } else if tw <= h && th <= w {
                true
            } else {
                continue;
            };
            let top = cy - (ls.len() as f64 - 1.0) * line_h / 2.0;
            let rot = if turn {
                format!(" transform=\"rotate(-90 {} {})\"", n(cx), n(cy))
            } else {
                String::new()
            };
            for (i, l) in ls.iter().enumerate() {
                let ly = top + i as f64 * line_h + size * 0.35;
                let weight = if i == 0 && ls.len() > 1 {
                    " font-weight=\"600\""
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<text x=\"{}\" y=\"{}\" font-size=\"{size}\" text-anchor=\"middle\"{weight}{rot} style=\"{style}\">{}</text>",
                    n(cx),
                    n(ly),
                    l
                );
            }
            return true;
        }
    }
    false
}

/// Diagonal lines across a rectangle (no `<pattern>`: one path, no ids).
fn hatch(out: &mut String, r: (f64, f64, f64, f64)) {
    let (x, y, w, h) = r;
    if w < 2.0 || h < 2.0 {
        return;
    }
    let mut d = String::new();
    // Lines X + Y = c, from the top-left corner to the bottom-right.
    let mut c = x + y + HATCH;
    while c < x + w + y + h {
        let (x0, x1) = ((c - (y + h)).max(x), (c - y).min(x + w));
        let _ = write!(d, "M{} {}L{} {}", n(x0), n(c - x0), n(x1), n(c - x1));
        c += HATCH;
    }
    if !d.is_empty() {
        let _ = write!(out, "<path d=\"{d}\" style=\"{HATCH_STYLE}\"/>");
    }
}

fn piece_svg(doc: &Doc, piece: &Piece, scale: f64) -> String {
    let s = &doc.stock[piece.stock];
    let board = s.width.is_none();
    let w = s.length * scale;
    let h = if board {
        BOARD_H
    } else {
        s.width.unwrap_or(0.0) * scale
    };
    let mut out = String::new();
    let title = format!("{} {}", escape(&s.name), stock_size(doc, s));
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{title}\" style=\"display:block;max-width:none\">",
        n(w + 2.0 * PAD),
        n(h + 2.0 * PAD),
        n(w + 2.0 * PAD),
        n(h + 2.0 * PAD)
    );
    let rect = |r: &Rect| -> (f64, f64, f64, f64) {
        if board {
            (PAD + r.x * scale, PAD, r.w * scale, h)
        } else {
            (
                PAD + r.x * scale,
                PAD + r.y * scale,
                r.w * scale,
                r.h * scale,
            )
        }
    };
    for o in &piece.offcuts {
        let (x, y, rw, rh) = rect(o);
        let size = if board {
            len(doc, o.w)
        } else {
            format!("{} \u{d7} {}", len(doc, o.h), len(doc, o.w))
        };
        let _ = write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" style=\"{OFFCUT_STYLE}\"><title>offcut {size}</title></rect>",
            n(x),
            n(y),
            n(rw),
            n(rh)
        );
        hatch(&mut out, (x, y, rw, rh));
        if rw >= 40.0 && rh >= 16.0 {
            label(&mut out, (x, y, rw, rh), &[&size], TEXT2);
        }
    }
    for p in &piece.placed {
        let part = &doc.parts[p.part];
        let Placed {
            x, y, w: pw, h: ph, ..
        } = *p;
        let (x, y, rw, rh) = rect(&Rect { x, y, w: pw, h: ph });
        let name = escape(&part.name);
        let size = part_size(doc, part, false);
        let turned = if p.rotated { " (turned)" } else { "" };
        let _ = write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" style=\"{PART_STYLE}\"><title>{name} {size}{turned}</title></rect>",
            n(x),
            n(y),
            n(rw),
            n(rh)
        );
        let lines: Vec<&str> = if board {
            vec![&name]
        } else {
            vec![&name, &size]
        };
        let one_line = format!("{name} {size}");
        if !board || !label(&mut out, (x, y, rw, rh), &[&one_line], TEXT) {
            label(&mut out, (x, y, rw, rh), &lines, TEXT);
        }
    }
    let _ = write!(
        out,
        "<rect x=\"{PAD}\" y=\"{PAD}\" width=\"{}\" height=\"{}\" style=\"{STOCK_STYLE}\"/>",
        n(w),
        n(h)
    );
    out.push_str("</svg>");
    out
}

/// Area (sheets) or length (boards) of a part as placed.
fn amount(p: &Placed, board: bool) -> f64 {
    if board {
        p.w
    } else {
        p.w * p.h
    }
}

fn stock_amount(s: &Stock) -> f64 {
    s.length * s.width.unwrap_or(1.0)
}

fn pct(waste: f64, total: f64) -> String {
    if total <= 0.0 {
        return "–".into();
    }
    format!("{:.0}%", (waste / total * 100.0).max(0.0))
}

/// The scale for sheets and for boards: the longest used piece of each kind
/// is `MAX_W` wide.
fn scales(doc: &Doc, layout: &Layout) -> (f64, f64) {
    let longest = |sheet: bool| {
        layout
            .pieces
            .iter()
            .map(|p| &doc.stock[p.stock])
            .filter(|s| s.width.is_some() == sheet)
            .map(|s| s.length)
            .fold(0.0, f64::max)
    };
    let sc = |l: f64| if l > 0.0 { MAX_W / l } else { 1.0 };
    (sc(longest(true)), sc(longest(false)))
}

/// The SVG drawings, one per piece, each with its caption.
pub fn drawings(doc: &Doc, layout: &Layout) -> Vec<(String, String)> {
    let (sheet_scale, board_scale) = scales(doc, layout);
    let mut nth = vec![0usize; doc.stock.len()];
    layout
        .pieces
        .iter()
        .map(|piece| {
            let s = &doc.stock[piece.stock];
            let board = s.width.is_none();
            nth[piece.stock] += 1;
            let used: f64 = piece.placed.iter().map(|p| amount(p, board)).sum();
            let caption = format!(
                "{} {} \u{b7} {} {} of {} \u{b7} {} waste",
                escape(&s.name),
                stock_size(doc, s),
                if board { "board" } else { "sheet" },
                nth[piece.stock],
                layout.used(piece.stock),
                pct(stock_amount(s) - used, stock_amount(s)),
            );
            (
                caption,
                piece_svg(doc, piece, if board { board_scale } else { sheet_scale }),
            )
        })
        .collect()
}

/// The whole answer for a block.
pub fn html(doc: &Doc, layout: &Layout) -> String {
    let mut out = String::from(
        "<div style=\"font-family:var(--font-sans, sans-serif);font-size:13px;line-height:1.4;color:var(--color-text-primary, currentColor)\">",
    );
    for (caption, svg) in drawings(doc, layout) {
        let _ = write!(
            out,
            "<div style=\"margin:0 0 12px\"><div style=\"font-size:12px;color:var(--color-text-secondary, currentColor);margin-bottom:3px\">{caption}</div>\
             <div style=\"overflow-x:auto\">{svg}</div></div>"
        );
    }
    summary(&mut out, doc, layout);
    out.push_str("</div>");
    out
}

fn summary(out: &mut String, doc: &Doc, layout: &Layout) {
    let u = doc.units.label();
    // Stock used.
    let _ = write!(
        out,
        "<table style=\"border-collapse:collapse;margin:4px 0 10px;font-size:13px\"><thead><tr>\
         <th style=\"{CELL}\">Stock</th><th style=\"{CELL}\">Size ({u})</th><th style=\"{CELL}\">Used</th><th style=\"{CELL}\">Waste</th></tr></thead><tbody>"
    );
    let mut totals = [(0.0f64, 0.0f64); 2]; // (stock, parts) for sheets, boards
    for (si, s) in doc.stock.iter().enumerate() {
        let board = s.width.is_none();
        let used = layout.used(si);
        let stock_total = used as f64 * stock_amount(s);
        let parts_total: f64 = layout
            .pieces
            .iter()
            .filter(|p| p.stock == si)
            .flat_map(|p| p.placed.iter())
            .map(|p| amount(p, board))
            .sum();
        let t = &mut totals[board as usize];
        t.0 += stock_total;
        t.1 += parts_total;
        let used_txt = match s.count {
            Some(c) => format!("{used} of {c}"),
            None if used > 0 => format!("{used} (buy {used})"),
            None => "0".into(),
        };
        let _ = write!(
            out,
            "<tr><td style=\"{CELL}\">{}</td><td style=\"{CELL}\">{}</td><td style=\"{CELL}\">{used_txt}</td><td style=\"{CELL}\">{}</td></tr>",
            escape(&s.name),
            stock_size(doc, s),
            if used > 0 { pct(stock_total - parts_total, stock_total) } else { "–".into() },
        );
    }
    out.push_str("</tbody></table>");

    let mut line = Vec::new();
    for (i, kind) in ["Sheet", "Board"].iter().enumerate() {
        let (stock, parts) = totals[i];
        if stock > 0.0 {
            line.push(format!("{kind} waste {}", pct(stock - parts, stock)));
        }
    }
    let total_parts: u32 = doc.parts.iter().map(|p| p.qty).sum();
    let not_cut: u32 = layout.unplaced.iter().map(|u| u.count).sum();
    line.push(format!(
        "{} of {total_parts} parts placed",
        total_parts - not_cut
    ));
    line.push(format!("kerf {} {u}", len(doc, doc.kerf)));
    let _ = write!(
        out,
        "<div style=\"margin:0 0 8px\">{}</div>",
        line.join(" \u{b7} ")
    );

    if !layout.unplaced.is_empty() {
        let _ = write!(
            out,
            "<div style=\"color:var(--color-danger, currentColor);margin:0 0 8px\"><strong>Didn't fit ({not_cut}):</strong><ul style=\"margin:2px 0 0;padding-left:20px\">"
        );
        for un in &layout.unplaced {
            let p = &doc.parts[un.part];
            let _ = write!(
                out,
                "<li>{} {} {u} \u{d7}{} (line {}): {}</li>",
                escape(&p.name),
                part_size(doc, p, true),
                un.count,
                p.line,
                escape(&un.reason)
            );
        }
        out.push_str("</ul></div>");
    }

    // The cut list itself.
    let _ = write!(
        out,
        "<table style=\"border-collapse:collapse;margin:4px 0;font-size:13px\"><thead><tr>\
         <th style=\"{CELL}\">Part</th><th style=\"{CELL}\">Size ({u})</th><th style=\"{CELL}\">Qty</th><th style=\"{CELL}\">From</th></tr></thead><tbody>"
    );
    for (pi, p) in doc.parts.iter().enumerate() {
        let mut from: Vec<&str> = Vec::new();
        for piece in &layout.pieces {
            let name = doc.stock[piece.stock].name.as_str();
            if piece.placed.iter().any(|pl| pl.part == pi) && !from.contains(&name) {
                from.push(name);
            }
        }
        let from = if from.is_empty() {
            "–".to_string()
        } else {
            escape(&from.join(", "))
        };
        let grain = if p.grain { " (grain)" } else { "" };
        let _ = write!(
            out,
            "<tr><td style=\"{CELL}\">{}{grain}</td><td style=\"{CELL}\">{}</td><td style=\"{CELL}\">{}</td><td style=\"{CELL}\">{from}</td></tr>",
            escape(&p.name),
            part_size(doc, p, true),
            p.qty
        );
    }
    out.push_str("</tbody></table>");
}

/// Every drawing stacked in one standalone SVG, for looking at outside hnotes.
#[cfg(test)]
pub fn standalone_svg(doc: &Doc, layout: &Layout) -> String {
    let mut body = String::new();
    let mut y = 0.0;
    let mut width: f64 = 0.0;
    for (caption, svg) in drawings(doc, layout) {
        let attr = |name: &str| -> f64 {
            let start = svg.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
            svg[start..start + svg[start..].find('"').unwrap()]
                .parse()
                .unwrap()
        };
        let (w, h) = (attr("width"), attr("height"));
        let _ = write!(
            body,
            "<text x=\"2\" y=\"{}\" font-size=\"12\" style=\"{TEXT2}\">{caption}</text>",
            n(y + 13.0)
        );
        let inner = svg.replacen("<svg ", &format!("<svg x=\"0\" y=\"{}\" ", n(y + 18.0)), 1);
        body.push_str(&inner);
        y += 18.0 + h + 14.0;
        width = width.max(w);
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" style=\"color:#222\">{body}</svg>\n",
        w = n(width),
        h = n(y)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::pack;
    use crate::parse::{parse, Defaults};

    fn render(src: &str) -> String {
        let doc = parse(src, &Defaults::default()).unwrap();
        let l = pack(&doc);
        html(&doc, &l)
    }

    #[test]
    fn note_text_is_escaped() {
        let out = render(
            "stock: <b>Ply</b> & \"co\" 48 x 96 x1\npart: <script>alert(1)</script> 10 x 20\npart: It's 200 x 200",
        );
        assert!(!out.contains("<script>") && !out.contains("<b>"), "{out}");
        assert!(out.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(out.contains("&lt;b&gt;Ply&lt;/b&gt; &amp; &quot;co&quot;"));
        assert!(out.contains("It&#39;s"));
        // The part that didn't fit is flagged.
        assert!(out.contains("Didn't fit (1)") && out.contains("bigger than any matching sheet"));
    }

    #[test]
    fn draws_one_svg_per_piece_with_theme_colours() {
        let out = render(
            "stock: Ply 48 x 96 x 3/4 x2\nstock: 2x4 96\npart: Side 24 x 30 x6\npart: Leg 30 x4",
        );
        // 24 x 30 sides: three per 48 x 96 sheet with a 1/8 kerf; legs: three per board.
        assert_eq!(out.matches("<svg ").count(), 4, "{out}");
        assert!(out.contains("Ply 48 \u{d7} 96 \u{d7} 3/4 \u{b7} sheet 1 of 2"));
        assert!(out.contains("2x4 96 \u{b7} board 1 of 2"));
        assert!(out.contains("var(--color-text-primary, currentColor)"));
        assert!(!out.contains('#'), "no hard-coded colours");
        assert!(out.contains(">Side</text>"));
        assert!(out.contains("10 of 10 parts placed"));
        assert!(out.contains("2 of 2"));
        assert!(out.contains("2 (buy 2)"));
    }

    #[test]
    fn waste_is_reported() {
        // One 50 x 100 part on a 100 x 100 sheet: half is waste.
        let doc = parse(
            "kerf: 0\nstock: S 100 x 100\npart: P 50 x 100",
            &Defaults::default(),
        )
        .unwrap();
        let out = html(&doc, &pack(&doc));
        assert!(out.contains("Sheet waste 50%"), "{out}");
    }

    #[test]
    fn hatch_stays_inside() {
        let mut out = String::new();
        hatch(&mut out, (10.0, 20.0, 30.0, 16.0));
        let d = out.split("d=\"").nth(1).unwrap().split('"').next().unwrap();
        let nums: Vec<f64> = d
            .split(['M', 'L', ' '])
            .filter(|t| !t.is_empty())
            .map(|t| t.parse().unwrap())
            .collect();
        assert!(nums.len() >= 4);
        for xy in nums.chunks(2) {
            assert!(
                (10.0..=40.0).contains(&xy[0]) && (20.0..=36.0).contains(&xy[1]),
                "{xy:?}"
            );
        }
    }

    #[test]
    fn labels_shrink_turn_or_drop() {
        let mut out = String::new();
        label(
            &mut out,
            (0.0, 0.0, 200.0, 40.0),
            &["Side", "24 \u{d7} 30"],
            TEXT,
        );
        assert_eq!(out.matches("<text").count(), 2);
        assert!(!out.contains("rotate"));
        let mut out = String::new();
        label(
            &mut out,
            (0.0, 0.0, 30.0, 200.0),
            &["Side", "24 \u{d7} 30"],
            TEXT,
        );
        assert!(out.contains("rotate(-90"));
        let mut out = String::new();
        label(
            &mut out,
            (0.0, 0.0, 5.0, 5.0),
            &["Side", "24 \u{d7} 30"],
            TEXT,
        );
        assert!(out.is_empty());
    }

    /// Writes `../tests/sample.svg` and `../tests/sample.html` for the README's example.
    #[test]
    fn write_samples() {
        let src = crate::starter(crate::units::Unit::In);
        let src = src
            .trim_start_matches("```cutlist\n")
            .trim_end_matches("```\n");
        let doc = parse(src, &Defaults::default()).unwrap();
        let l = pack(&doc);
        assert!(l.unplaced.is_empty(), "{:?}", l.unplaced);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sample.svg"), standalone_svg(&doc, &l)).unwrap();
        std::fs::write(
            dir.join("sample.html"),
            format!("<!DOCTYPE html><meta charset=\"utf-8\"><title>cutlist sample</title><body style=\"color:#222;max-width:700px\">{}</body>\n", html(&doc, &l)),
        )
        .unwrap();
    }
}
