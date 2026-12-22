//! What to add and how: the Sources columns, which items are new, and the row
//! each one becomes. Pure functions only (no host calls), unit-tested natively.

use crate::parse::Item;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub const TYPES: [&str; 6] = ["Book", "Article", "Video", "Course", "Paper", "Podcast"];
/// How many remembered items to keep per feed (more if the feed itself is longer).
pub const SEEN_LIMIT: usize = 500;

/// One column we write: its id, its exact name and, for selects, its options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub id: String,
    pub name: String,
    pub options: Vec<String>,
}

impl Column {
    /// The option matching `want` (any case), spelled as the database spells
    /// it; `want` itself when the column has no options listed.
    pub fn option(&self, want: &str) -> Option<String> {
        if self.options.is_empty() {
            return Some(want.to_string());
        }
        self.options.iter().find(|o| o.eq_ignore_ascii_case(want)).cloned()
    }
}

/// The Sources columns this plugin writes, found by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Columns {
    pub title: Column,
    pub status: Column,
    pub link: Column,
    pub kind: Option<Column>,
    pub author: Option<Column>,
}

/// Find the columns by name (any case) in a `db::schema` answer. Title,
/// Status and Link are required; the error names the missing ones.
pub fn find_columns(schema: &Value) -> Result<Columns, String> {
    let cols = schema.get("columns").and_then(Value::as_array).cloned().unwrap_or_default();
    let find = |name: &str| -> Option<Column> {
        cols.iter().find_map(|c| {
            let n = c.get("name")?.as_str()?;
            if !n.trim().eq_ignore_ascii_case(name) {
                return None;
            }
            let options = c
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            o.as_str()
                                .or_else(|| o.get("name").and_then(Value::as_str))
                                .or_else(|| o.get("value").and_then(Value::as_str))
                                .or_else(|| o.get("label").and_then(Value::as_str))
                                .map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Column { id: c.get("id")?.as_str()?.to_string(), name: n.to_string(), options })
        })
    };
    match (find("Title"), find("Status"), find("Link")) {
        (Some(title), Some(status), Some(link)) => {
            Ok(Columns { title, status, link, kind: find("Type"), author: find("Author") })
        }
        (title, status, link) => {
            let missing: Vec<&str> = [("Title", title.is_none()), ("Status", status.is_none()), ("Link", link.is_none())]
                .into_iter()
                .filter_map(|(n, m)| m.then_some(n))
                .collect();
            Err(format!("the Sources database has no {} column", missing.join(", ")))
        }
    }
}

/// A feed from the `feeds` list setting.
#[derive(Debug, Clone, Deserialize)]
pub struct FeedSetting {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

/// The Type a feed's items get: the feed's own type, else the default, else
/// Article; always one of [`TYPES`] (any case accepted).
pub fn feed_type(feed: Option<&str>, default: Option<&str>) -> &'static str {
    let norm = |t: Option<&str>| t.and_then(|t| TYPES.iter().copied().find(|x| x.eq_ignore_ascii_case(t.trim())));
    norm(feed).or_else(|| norm(default)).unwrap_or("Article")
}

/// The row for one item, keyed by column id. Empty fields are left out, as
/// are Type values the column doesn't offer.
pub fn row_for(item: &Item, cols: &Columns, kind: &str, feed_name: &str) -> Value {
    let mut row = Map::new();
    let title = if !item.title.is_empty() {
        item.title.clone()
    } else if !item.link.is_empty() {
        item.link.clone()
    } else {
        "(untitled)".to_string()
    };
    row.insert(cols.title.id.clone(), Value::String(title));
    let status = cols.status.option("To read").unwrap_or_else(|| "To read".to_string());
    row.insert(cols.status.id.clone(), Value::String(status));
    if !item.link.is_empty() {
        row.insert(cols.link.id.clone(), Value::String(item.link.clone()));
    }
    if let Some(c) = &cols.kind {
        if let Some(v) = c.option(kind) {
            row.insert(c.id.clone(), Value::String(v));
        }
    }
    if let Some(c) = &cols.author {
        let author = if item.author.is_empty() { feed_name } else { &item.author };
        if !author.is_empty() {
            row.insert(c.id.clone(), Value::String(author.to_string()));
        }
    }
    Value::Object(row)
}

/// What a feed's check remembers between runs (in the plugin's data folder).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FeedState {
    #[serde(default)]
    pub url: String,
    /// Keys of the items seen, newest first.
    #[serde(default)]
    pub seen: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

/// Put items oldest first: by date when every item has one, otherwise the
/// reverse of the feed's order (feeds list newest first). Items with nothing
/// to remember them by are dropped.
pub fn oldest_first(mut items: Vec<Item>) -> Vec<Item> {
    items.retain(|i| !i.key().is_empty());
    if items.iter().all(|i| i.date.is_some()) {
        // Stable: equal dates keep the reversed feed order.
        items.reverse();
        items.sort_by_key(|i| i.date);
    } else {
        items.reverse();
    }
    // The same item twice in one feed: keep the first (oldest) copy.
    let mut keys = HashSet::new();
    items.retain(|i| keys.insert(i.key().to_string()));
    items
}

/// The items (oldest first) not seen before. On a feed's first check
/// (`state` is `None`) only the newest `first_run` of them.
pub fn new_items<'a>(items: &'a [Item], state: Option<&FeedState>, first_run: usize) -> Vec<&'a Item> {
    match state {
        None => {
            let skip = items.len().saturating_sub(first_run);
            items[skip..].iter().collect()
        }
        Some(st) => {
            let seen: HashSet<&str> = st.seen.iter().map(String::as_str).collect();
            items
                .iter()
                .filter(|i| !seen.contains(i.key()) && (i.link.is_empty() || !seen.contains(i.link.as_str())))
                .collect()
        }
    }
}

/// The new remembered set: every item now in the feed (newest first) except
/// those still `pending` (not added because the check stopped), then the
/// older remembered keys, cut to [`SEEN_LIMIT`] (or the feed's length if longer).
pub fn remember(items: &[Item], old: &[String], pending: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut have = HashSet::new();
    for i in items.iter().rev() {
        let k = i.key().to_string();
        if !pending.contains(&k) && have.insert(k.clone()) {
            out.push(k);
        }
    }
    let limit = SEEN_LIMIT.max(out.len());
    for k in old {
        if out.len() >= limit {
            break;
        }
        if have.insert(k.clone()) {
            out.push(k.clone());
        }
    }
    out
}

/// A SQL string literal.
pub fn sql_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `SELECT [Link] FROM data WHERE [Link] IN (…)` for these links.
pub fn links_query(link_col: &str, links: &[&str]) -> String {
    let col = format!("[{}]", link_col.replace(']', ""));
    let list: Vec<String> = links.iter().map(|l| sql_str(l)).collect();
    format!("SELECT {col} FROM data WHERE {col} IN ({})", list.join(", "))
}

/// Every string cell of a `db::query` answer, trimmed. (Robust to the row id
/// coming first in each row.)
pub fn strings_in(result: &Value) -> HashSet<String> {
    result
        .get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A short, file-name-safe name for a feed's state file (FNV-1a of its URL).
pub fn state_file(url: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.trim().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("feeds/{h:016x}.json")
}

/// "Feeds: 3 new items", plus the feeds that failed.
pub fn summary(added: usize, failed: &[(String, String)]) -> String {
    let mut msg = format!("Feeds: {added} new item{}", if added == 1 { "" } else { "s" });
    if !failed.is_empty() {
        let list: Vec<String> = failed.iter().map(|(n, e)| format!("{n} ({e})")).collect();
        msg.push_str(&format!("; failed: {}", list.join(", ")));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, link: &str, date: Option<i64>) -> Item {
        Item { id: id.into(), title: format!("T {id}"), link: link.into(), author: String::new(), date }
    }

    fn schema() -> Value {
        json!({ "name": "Sources", "columns": [
            { "id": "c1", "name": "Title", "type": "text" },
            { "id": "c2", "name": "Note", "type": "note_link" },
            { "id": "c3", "name": "type", "type": "select", "options": ["Book", "Article", "Video", "Course", "Paper", "Podcast"] },
            { "id": "c4", "name": "Author", "type": "text" },
            { "id": "c5", "name": "Status", "type": "select", "options": ["To read", "Reading", "Read"] },
            { "id": "c9", "name": "LINK", "type": "url" }
        ]})
    }

    #[test]
    fn finds_columns_by_name_any_case() {
        let c = find_columns(&schema()).unwrap();
        assert_eq!((c.title.id.as_str(), c.status.id.as_str(), c.link.id.as_str()), ("c1", "c5", "c9"));
        assert_eq!(c.link.name, "LINK");
        assert_eq!(c.kind.as_ref().unwrap().id, "c3");
        assert_eq!(c.author.as_ref().unwrap().id, "c4");
    }

    #[test]
    fn missing_required_columns_are_an_error() {
        let s = json!({ "columns": [{ "id": "a", "name": "Title" }] });
        let e = find_columns(&s).unwrap_err();
        assert!(e.contains("Status, Link"), "{e}");
        let s = json!({ "columns": [{ "id": "a", "name": "Title" }, { "id": "b", "name": "Status" }, { "id": "c", "name": "Link" }] });
        let c = find_columns(&s).unwrap();
        assert!(c.kind.is_none() && c.author.is_none());
    }

    #[test]
    fn maps_an_item_to_a_row() {
        let c = find_columns(&schema()).unwrap();
        let mut it = item("x", "https://e/x", None);
        it.title = "Hello".into();
        it.author = "Ada".into();
        assert_eq!(
            row_for(&it, &c, "Podcast", "My feed"),
            json!({ "c1": "Hello", "c5": "To read", "c9": "https://e/x", "c3": "Podcast", "c4": "Ada" })
        );
        // No author: the feed's name. No title: the link.
        it.author.clear();
        it.title.clear();
        assert_eq!(
            row_for(&it, &c, "Article", "My feed"),
            json!({ "c1": "https://e/x", "c5": "To read", "c9": "https://e/x", "c3": "Article", "c4": "My feed" })
        );
    }

    #[test]
    fn select_options_follow_the_database_spelling() {
        let mut c = find_columns(&schema()).unwrap();
        c.status.options = vec!["to READ".into()];
        c.kind.as_mut().unwrap().options = vec!["Book".into()];
        let row = row_for(&item("x", "https://e/x", None), &c, "Article", "");
        assert_eq!(row["c5"], "to READ");
        assert!(row.get("c3").is_none(), "Article isn't offered: left empty");
        assert!(row.get("c4").is_none(), "no author and no feed name");
    }

    #[test]
    fn feed_types() {
        assert_eq!(feed_type(Some("podcast"), Some("Video")), "Podcast");
        assert_eq!(feed_type(Some(""), Some("Video")), "Video");
        assert_eq!(feed_type(None, Some("nonsense")), "Article");
        assert_eq!(feed_type(None, None), "Article");
    }

    #[test]
    fn orders_oldest_first() {
        let dated = vec![item("b", "", Some(2)), item("c", "", Some(3)), item("a", "", Some(1))];
        let keys: Vec<String> = oldest_first(dated).iter().map(|i| i.id.clone()).collect();
        assert_eq!(keys, ["a", "b", "c"]);
        // Undated: the feed lists newest first. Keyless and repeated items go.
        let undated = vec![item("c", "", None), item("b", "", Some(5)), Item::default(), item("c", "", None), item("a", "", None)];
        let keys: Vec<String> = oldest_first(undated).iter().map(|i| i.id.clone()).collect();
        assert_eq!(keys, ["a", "c", "b"]);
    }

    #[test]
    fn first_run_takes_the_newest_few() {
        let items: Vec<Item> = (1..=8).map(|n| item(&n.to_string(), "", Some(n))).collect();
        let got: Vec<&str> = new_items(&items, None, 3).iter().map(|i| i.id.as_str()).collect();
        assert_eq!(got, ["6", "7", "8"]);
        assert!(new_items(&items, None, 0).is_empty());
        assert_eq!(new_items(&items, None, 50).len(), 8);
    }

    #[test]
    fn dedupes_by_id_and_by_link() {
        let items = vec![item("1", "https://e/1", None), item("2", "https://e/2", None), item("", "https://e/3", None)];
        let st = FeedState { seen: vec!["1".into(), "https://e/2".into()], ..Default::default() };
        let got: Vec<&str> = new_items(&items, Some(&st), 5).iter().map(|i| i.key()).collect();
        assert_eq!(got, ["https://e/3"]);
    }

    #[test]
    fn remembered_set_is_bounded_and_skips_pending() {
        let items: Vec<Item> = (0..3).map(|n| item(&format!("n{n}"), "", None)).collect();
        let old: Vec<String> = (0..1000).map(|n| format!("o{n}")).collect();
        let pending: HashSet<String> = ["n2".to_string()].into();
        let seen = remember(&items, &old, &pending);
        assert_eq!(seen.len(), SEEN_LIMIT);
        assert_eq!(&seen[..3], ["n1", "n0", "o0"]);
        assert!(!seen.contains(&"n2".to_string()));
        // A feed longer than the limit is remembered whole.
        let many: Vec<Item> = (0..600).map(|n| item(&format!("m{n}"), "", None)).collect();
        assert_eq!(remember(&many, &old, &HashSet::new()).len(), 600);
    }

    #[test]
    fn link_lookup_query_and_result() {
        assert_eq!(
            links_query("Link", &["https://e/a", "https://e/it's"]),
            "SELECT [Link] FROM data WHERE [Link] IN ('https://e/a', 'https://e/it''s')"
        );
        let r = json!({ "columns": ["Link"], "rows": [["row_1", " https://e/a "], [null], ["https://e/b"]] });
        let s = strings_in(&r);
        assert!(s.contains("https://e/a") && s.contains("https://e/b"));
    }

    #[test]
    fn state_files_and_summary() {
        assert_eq!(state_file("https://e/feed"), state_file(" https://e/feed "));
        assert_ne!(state_file("https://e/feed"), state_file("https://e/other"));
        assert!(state_file("x").starts_with("feeds/") && state_file("x").ends_with(".json"));
        assert_eq!(summary(1, &[]), "Feeds: 1 new item");
        assert_eq!(
            summary(3, &[("Blog".into(), "HTTP 404".into())]),
            "Feeds: 3 new items; failed: Blog (HTTP 404)"
        );
    }
}
