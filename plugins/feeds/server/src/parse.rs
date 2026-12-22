//! Feed parsing: RSS 2.0, RSS 1.0 (RDF) and Atom, into a flat list of items.
//! Pure functions only, so it is all unit-tested natively.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

/// One entry of a feed, with whatever fields it had.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// `<guid>`, Atom `<id>` or RDF `rdf:about`.
    pub id: String,
    pub title: String,
    pub link: String,
    pub author: String,
    /// Unix seconds, when the item had a date we could read.
    pub date: Option<i64>,
}

impl Item {
    /// What the item is remembered by: its id, else its link, else its title.
    pub fn key(&self) -> &str {
        if !self.id.is_empty() {
            &self.id
        } else if !self.link.is_empty() {
            &self.link
        } else {
            &self.title
        }
    }
}

/// Turn a response body into text: honours a BOM and the XML declaration's
/// `encoding` (UTF-8, ISO-8859-1/Latin-1, Windows-1252); anything else is
/// read as UTF-8 with bad bytes replaced.
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_ascii_lowercase();
    let single_byte = ["iso-8859-1", "latin1", "latin-1", "windows-1252", "cp1252", "us-ascii"]
        .iter()
        .any(|e| head.contains(&format!("encoding=\"{e}\"")) || head.contains(&format!("encoding='{e}'")));
    if single_byte {
        bytes.iter().map(|&b| cp1252(b)).collect()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Windows-1252 (a superset of Latin-1 for printable text).
fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

/// Which field of an item the text being read belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Link,
    Id,
    Author,
    AuthorName,
    Creator,
    Date,
    Ignore,
}

/// Parse an RSS 2.0, RSS 1.0 or Atom document. Fails if the document isn't a
/// feed at all; a feed with a broken tail keeps the items read before it.
pub fn parse_feed(text: &str) -> Result<Vec<Item>, String> {
    let mut reader = Reader::from_str(text);
    {
        let c = reader.config_mut();
        c.expand_empty_elements = true;
        c.check_end_names = false;
        c.trim_text(false);
    }

    let mut is_feed = false;
    let mut items: Vec<Item> = Vec::new();
    // Depth of the open elements; `item_depth` is the depth of the current
    // `<item>`/`<entry>` element, if inside one.
    let mut depth = 0usize;
    let mut item_depth: Option<usize> = None;
    let mut cur = Item::default();
    // Raw text pieces for the field being captured, and where it started.
    let mut field: Option<(Field, usize)> = None;
    let mut buf = String::new();
    // Per item: the Atom author's `<name>`, RSS `<author>` text, `dc:creator`,
    // the first usable date, and Atom link preference (alternate wins).
    let mut author_name = String::new();
    let mut author_text = String::new();
    let mut creator = String::new();
    let mut link_is_alternate = false;

    loop {
        let ev = match reader.read_event() {
            Ok(ev) => ev,
            Err(e) => {
                if is_feed && !items.is_empty() {
                    break;
                }
                return Err(format!("not a readable feed: {e}"));
            }
        };
        match ev {
            Event::Start(e) => {
                depth += 1;
                let name = local(&e);
                if depth == 1 {
                    is_feed = matches!(name.as_str(), "rss" | "feed" | "rdf");
                    if !is_feed {
                        return Err("not an RSS or Atom feed".into());
                    }
                }
                match item_depth {
                    None if name == "item" || name == "entry" => {
                        item_depth = Some(depth);
                        cur = Item::default();
                        author_name.clear();
                        author_text.clear();
                        creator.clear();
                        link_is_alternate = false;
                        if let Some(about) = attr(&e, "about") {
                            cur.id = about;
                        }
                    }
                    Some(d) if field.is_none() && depth == d + 1 => {
                        let f = match name.as_str() {
                            "title" => Field::Title,
                            "link" => {
                                // Atom: <link rel="alternate" href="…"/>; RSS: text.
                                if let Some(href) = attr(&e, "href") {
                                    let rel = attr(&e, "rel").unwrap_or_default().to_ascii_lowercase();
                                    if rel.is_empty() || rel == "alternate" {
                                        if !link_is_alternate {
                                            cur.link = clean(&href);
                                            link_is_alternate = true;
                                        }
                                    } else if cur.link.is_empty() && !matches!(rel.as_str(), "self" | "enclosure" | "replies" | "edit") {
                                        cur.link = clean(&href);
                                    }
                                    Field::Ignore
                                } else {
                                    Field::Link
                                }
                            }
                            "guid" | "id" => Field::Id,
                            "author" => Field::Author,
                            "creator" => Field::Creator,
                            "pubdate" | "published" | "updated" | "date" | "issued" | "modified" => Field::Date,
                            _ => Field::Ignore,
                        };
                        buf.clear();
                        field = Some((f, depth));
                    }
                    Some(d) if matches!(field, Some((Field::Author, fd)) if fd == depth - 1) && depth == d + 2 => {
                        // Inside an Atom <author>: only <name> matters.
                        if name == "name" {
                            buf.clear();
                            field = Some((Field::AuthorName, depth));
                        }
                    }
                    _ => {}
                }
            }
            Event::End(_) => {
                if let Some((f, fd)) = field {
                    if fd == depth {
                        let text = clean(&buf);
                        match f {
                            Field::Title => cur.title = strip_tags(&text),
                            Field::Link => {
                                if cur.link.is_empty() {
                                    cur.link = text;
                                }
                            }
                            Field::Id => {
                                if cur.id.is_empty() {
                                    cur.id = text;
                                }
                            }
                            Field::Author => {
                                if author_text.is_empty() {
                                    author_text = text;
                                }
                            }
                            Field::AuthorName => {
                                if author_name.is_empty() {
                                    author_name = text;
                                }
                            }
                            Field::Creator => {
                                if creator.is_empty() {
                                    creator = text;
                                }
                            }
                            Field::Date => {
                                if cur.date.is_none() {
                                    cur.date = parse_date(&text);
                                }
                            }
                            Field::Ignore => {}
                        }
                        buf.clear();
                        // Back to the <author> element after its <name>.
                        field = if f == Field::AuthorName { Some((Field::Author, depth - 1)) } else { None };
                    }
                }
                if item_depth == Some(depth) {
                    cur.author = pick_author(&author_name, &creator, &author_text);
                    items.push(std::mem::take(&mut cur));
                    item_depth = None;
                    field = None;
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(t) => {
                if matches!(field, Some((f, _)) if f != Field::Ignore) {
                    buf.push_str(&unescape(&String::from_utf8_lossy(&t)));
                }
            }
            Event::CData(t) => {
                if matches!(field, Some((f, _)) if f != Field::Ignore) {
                    buf.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !is_feed {
        return Err("not an RSS or Atom feed".into());
    }
    Ok(items)
}

fn local(e: &BytesStart) -> String {
    String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase()
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (a.key.local_name().as_ref().eq_ignore_ascii_case(name.as_bytes()))
            .then(|| unescape(&String::from_utf8_lossy(&a.value)))
    })
}

/// The best author: Atom `<name>`, then `dc:creator`, then RSS `<author>`
/// (`jane@example.com (Jane Doe)` becomes `Jane Doe`).
fn pick_author(name: &str, creator: &str, author: &str) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    if !creator.is_empty() {
        return creator.to_string();
    }
    if let (Some(open), true) = (author.find('('), author.ends_with(')')) {
        let inner = author[open + 1..author.len() - 1].trim();
        if !inner.is_empty() {
            return inner.to_string();
        }
    }
    author.to_string()
}

/// Collapse whitespace and trim.
fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Drop HTML tags (titles sometimes carry escaped markup) and decode the
/// entities that were inside them.
fn strip_tags(s: &str) -> String {
    if !s.contains('<') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    clean(&unescape(&out))
}

/// Decode XML entities, numeric references and the HTML named entities that
/// feeds commonly use without declaring. Unknown entities are left as they are.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..].find(|c: char| c == ';' || c == '&' || c.is_whitespace()).map(|j| j + 1);
        match end.filter(|&j| rest.as_bytes()[j] == b';' && j <= 12) {
            Some(j) => {
                let name = &rest[1..j];
                match entity(name) {
                    Some(c) => {
                        out.push(c);
                        rest = &rest[j + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "hellip" => '…',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "eacute" => 'é',
        "egrave" => 'è',
        "aacute" => 'á',
        "agrave" => 'à',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "auml" => 'ä',
        "szlig" => 'ß',
        "middot" => '·',
        "bull" => '•',
        _ => return None,
    })
}

/// Read an RFC 822 (`Tue, 10 Jun 2003 04:00:00 GMT`) or RFC 3339
/// (`2003-12-13T18:30:02Z`) date into Unix seconds.
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.as_bytes().first()?.is_ascii_digit() && s.len() >= 10 && s.as_bytes()[4] == b'-' {
        parse_rfc3339(s)
    } else {
        parse_rfc822(s)
    }
}

fn parse_rfc3339(s: &str) -> Option<i64> {
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let mut secs = days_from_civil(year, month, day)? * 86_400;
    let rest = s.get(10..).unwrap_or("");
    if rest.is_empty() {
        return Some(secs);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let h: i64 = rest.get(0..2)?.parse().ok()?;
    let m: i64 = rest.get(3..5)?.parse().ok()?;
    let mut tail = rest.get(5..).unwrap_or("");
    let mut sec = 0i64;
    if let Some(t) = tail.strip_prefix(':') {
        sec = t.get(0..2)?.parse().ok()?;
        tail = t.get(2..).unwrap_or("");
    }
    // Fractional seconds.
    if let Some(t) = tail.strip_prefix('.') {
        tail = t.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    secs += h * 3600 + m * 60 + sec;
    Some(secs - zone_offset(tail)?)
}

fn parse_rfc822(s: &str) -> Option<i64> {
    // Drop the weekday ("Tue,") if present.
    let s = match s.find(',') {
        Some(i) => &s[i + 1..],
        None => s,
    };
    let mut parts = s.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let mon = parts.next()?.to_ascii_lowercase();
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| mon.starts_with(m))? as u32
        + 1;
    let mut year: i64 = parts.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut secs = days_from_civil(year, month, day)? * 86_400;
    if let Some(time) = parts.next() {
        let mut t = time.split(':');
        let h: i64 = t.next()?.parse().ok()?;
        let m: i64 = t.next().unwrap_or("0").parse().ok()?;
        let sec: i64 = t.next().unwrap_or("0").parse().ok()?;
        secs += h * 3600 + m * 60 + sec;
        secs -= zone_offset(parts.next().unwrap_or("GMT")).unwrap_or(0);
    }
    Some(secs)
}

/// A time zone's offset east of UTC in seconds: `Z`, `+02:00`, `-0500`,
/// `GMT`, `UT`, US zone names. `None` when unreadable.
fn zone_offset(z: &str) -> Option<i64> {
    let z = z.trim();
    let hours = match z.to_ascii_uppercase().as_str() {
        "" | "Z" | "GMT" | "UT" | "UTC" => 0,
        "EST" | "CDT" => -5,
        "EDT" => -4,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" => -8,
        _ => {
            let sign = match z.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let digits: String = z[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() != 4 {
                return None;
            }
            let h: i64 = digits[0..2].parse().ok()?;
            let m: i64 = digits[2..4].parse().ok()?;
            return Some(sign * (h * 3600 + m * 60));
        }
    };
    Some(hours * 3600)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
<channel>
  <title>Example blog</title>
  <link>https://example.com/</link>
  <item>
    <title><![CDATA[Newest & <b>best</b>]]></title>
    <link>https://example.com/3</link>
    <guid isPermaLink="false">post-3</guid>
    <dc:creator>Ada Lovelace</dc:creator>
    <pubDate>Wed, 02 Dec 2026 10:00:00 +0000</pubDate>
  </item>
  <item>
    <title>Fish &amp; chips&nbsp;tonight</title>
    <link>
      https://example.com/2
    </link>
    <author>bob@example.com (Bob Smith)</author>
    <pubDate>Tue, 01 Dec 2026 10:00:00 GMT</pubDate>
  </item>
  <item>
    <description>No title, no link</description>
  </item>
</channel>
</rss>"#;

    const ATOM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom feed</title>
  <link href="https://example.org/" rel="alternate"/>
  <entry>
    <title type="html">Second &lt;em&gt;post&lt;/em&gt;</title>
    <link rel="self" href="https://example.org/api/2"/>
    <link rel="alternate" type="text/html" href="https://example.org/2"/>
    <id>urn:uuid:2</id>
    <updated>2026-12-02T09:30:00+01:00</updated>
    <author><name>Grace Hopper</name><email>grace@example.org</email></author>
  </entry>
  <entry>
    <title>First post</title>
    <link href="https://example.org/1"/>
    <id>urn:uuid:1</id>
    <published>2026-12-01T08:00:00.123Z</published>
  </entry>
</feed>"#;

    const RDF: &str = r#"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/"
         xmlns:dc="http://purl.org/dc/elements/1.1/">
  <channel rdf:about="https://example.net/"><title>RDF</title></channel>
  <item rdf:about="https://example.net/a">
    <title>RDF item</title>
    <link>https://example.net/a</link>
    <dc:date>2026-11-30</dc:date>
  </item>
</rdf:RDF>"#;

    #[test]
    fn parses_rss2() {
        let items = parse_feed(RSS).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "Newest & best");
        assert_eq!(items[0].link, "https://example.com/3");
        assert_eq!(items[0].id, "post-3");
        assert_eq!(items[0].author, "Ada Lovelace");
        assert_eq!(items[0].date, parse_date("2026-12-02T10:00:00Z"));
        assert_eq!(items[1].title, "Fish & chips\u{a0}tonight".split_whitespace().collect::<Vec<_>>().join(" "));
        assert_eq!(items[1].link, "https://example.com/2");
        assert_eq!(items[1].author, "Bob Smith");
        assert_eq!(items[1].key(), "https://example.com/2");
        assert_eq!(items[2], Item::default());
    }

    #[test]
    fn parses_atom() {
        let items = parse_feed(ATOM).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Second post");
        assert_eq!(items[0].link, "https://example.org/2");
        assert_eq!(items[0].id, "urn:uuid:2");
        assert_eq!(items[0].author, "Grace Hopper");
        assert_eq!(items[0].date, parse_date("2026-12-02T08:30:00Z"));
        assert_eq!(items[1].link, "https://example.org/1");
        assert_eq!(items[1].author, "");
        assert_eq!(items[1].date, parse_date("2026-12-01T08:00:00Z"));
    }

    #[test]
    fn parses_rdf() {
        let items = parse_feed(RDF).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "https://example.net/a");
        assert_eq!(items[0].title, "RDF item");
        assert_eq!(items[0].date, parse_date("2026-11-30T00:00:00Z"));
    }

    #[test]
    fn rejects_non_feeds() {
        assert!(parse_feed("<html><body>hi</body></html>").is_err());
        assert!(parse_feed("not xml at all").is_err());
        assert!(parse_feed("").is_err());
    }

    #[test]
    fn keeps_items_before_a_broken_tail() {
        let broken = "<rss><channel><item><title>A</title><link>https://a</link></item><item><title>B</ti";
        let items = parse_feed(broken).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "A");
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_date("Thu, 01 Jan 1970 01:00:00 +0100"), Some(0));
        assert_eq!(parse_date("1 Jan 1970 00:00 EST"), Some(5 * 3600));
        assert_eq!(parse_date("2000-03-01T00:00:00-00:30"), Some(951_868_800 + 1800));
        assert_eq!(parse_date("garbage"), None);
    }

    #[test]
    fn entities_and_encodings() {
        assert_eq!(unescape("a &amp; b &#233; &#x41; &unknown; & c"), "a & b é A &unknown; & c");
        let latin = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><rss>caf\xe9 \x93q\x94</rss>";
        assert!(decode(latin).contains("café “q”"));
        assert_eq!(decode(b"\xEF\xBB\xBF<rss/>"), "<rss/>");
    }
}
