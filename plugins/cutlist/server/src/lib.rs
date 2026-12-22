//! Cut list: a `cutlist` code block that lays parts out on the stock you
//! have and draws the cutting plan. See the README for the block format.

use hnotes_plugin::ui::{CommandReply, FenceReply, UiRequest};
use hnotes_plugin::{settings, Request, Response, Result};

mod pack;
mod parse;
mod render;
mod units;

use parse::Defaults;
use units::Unit;

hnotes_plugin::entry!(handle);

fn handle(req: Request) -> Result<Response> {
    let defaults = defaults_from_settings();
    match req.ui() {
        Some(Ok(UiRequest::Fence(f))) => Ok(render_block(&f.source, &defaults).into()),
        Some(Ok(UiRequest::Slash(_))) | Some(Ok(UiRequest::Command(_))) => {
            Ok(CommandReply::new().insert(starter(defaults.units)).into())
        }
        Some(Ok(UiRequest::View(_))) => Err("this plugin has no views".into()),
        Some(Err(e)) => Err(e),
        None => Err(
            "send a cutlist block: {\"kind\":\"fence\",\"language\":\"cutlist\",\"source\":\"…\"}"
                .into(),
        ),
    }
}

/// The workspace's settings: `default_units` (`in`/`mm`) and `default_kerf`.
fn defaults_from_settings() -> Defaults {
    Defaults {
        units: settings::get("default_units")
            .and_then(|u| Unit::parse_block(&u))
            .unwrap_or(Unit::In),
        kerf: settings::get("default_kerf")
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty()),
    }
}

/// Parse, pack and draw a block; its mistakes become the block's error.
fn render_block(source: &str, defaults: &Defaults) -> FenceReply {
    match parse::parse(source, defaults) {
        Ok(doc) => FenceReply::Html(render::html(&doc, &pack::pack(&doc))),
        Err(errors) => FenceReply::Error(errors.join("\n")),
    }
}

/// The block "Insert cut list" adds, in the workspace's units.
fn starter(units: Unit) -> String {
    let body = match units {
        Unit::Mm | Unit::Cm => {
            "units: mm\n\
             kerf: 3\n\
             # stock you have: name, width x length [x thickness], count (none = as many as needed)\n\
             stock: Plywood 1220 x 2440 x 18  x2\n\
             stock: Batten 45x45 2400  x4       # one size = a board, cut by length\n\
             # parts you need: name, width x length [x thickness], count; 'grain' = don't turn it\n\
             part: Side    300 x 760 x 18  x2  grain\n\
             part: Shelf   300 x 570       x4\n\
             part: Top     320 x 620       x1\n\
             part: Leg     760  x4\n\
             part: Rail    520  x4\n"
        }
        _ => {
            "units: in\n\
             kerf: 1/8\n\
             # stock you have: name, width x length [x thickness], count (none = as many as needed)\n\
             stock: Plywood 48 x 96 x 3/4  x2\n\
             stock: 2x4 96  x4                 # one size = a board, cut by length\n\
             # parts you need: name, width x length [x thickness], count; 'grain' = don't turn it\n\
             part: Side    11 1/4 x 30 x 3/4  x2  grain\n\
             part: Shelf   11 1/4 x 22 1/2    x4\n\
             part: Top     12 x 24            x1\n\
             part: Leg     30  x4\n\
             part: Rail    20 1/2  x4\n"
        }
    };
    format!("```cutlist\n{body}```\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starters_render_without_errors() {
        for u in [Unit::In, Unit::Mm] {
            let block = starter(u);
            assert!(block.starts_with("```cutlist\n") && block.ends_with("```\n"));
            let src = block
                .trim_start_matches("```cutlist\n")
                .trim_end_matches("```\n");
            match render_block(src, &Defaults::default()) {
                FenceReply::Html(h) => assert!(!h.contains("Didn't fit"), "{h}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn mistakes_become_the_block_error() {
        match render_block("part: A 10 x\nfoo", &Defaults::default()) {
            FenceReply::Error(e) => {
                assert_eq!(e, "line 1: expected a size after 'x'\nline 2: expected 'key: value', like 'part: Shelf 11 x 22 x2'")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn off_wasm_settings_fall_back() {
        assert_eq!(defaults_from_settings(), Defaults::default());
    }
}
