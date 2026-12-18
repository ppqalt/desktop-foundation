//! Valve text KeyValues. Keep original bytes outside edited scalar ranges.
use crate::{Result, invalid};
use std::ops::Range;

struct Node {
    key: Range<usize>,
    value: Range<usize>,
    children: Option<Vec<Node>>,
}
struct Parser<'a> {
    s: &'a str,
    i: usize,
}
impl Parser<'_> {
    fn skip(&mut self) {
        loop {
            while self
                .s
                .as_bytes()
                .get(self.i)
                .is_some_and(u8::is_ascii_whitespace)
            {
                self.i += 1
            }
            if !self.s[self.i..].starts_with("//") {
                break;
            }
            self.i += self.s[self.i..].find('\n').unwrap_or(self.s.len() - self.i);
        }
    }
    fn quoted(&mut self) -> Result<Range<usize>> {
        let start = self.i;
        let b = self.s.as_bytes();
        if b.get(start) != Some(&b'"') {
            return Err(invalid("Expected quoted Steam VDF token"));
        }
        self.i += 1;
        while self.i < b.len() {
            let c = b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(start + 1..self.i - 1),
                b'\\' => self.i += 1,
                _ => (),
            }
        }
        Err(invalid("Unterminated Steam VDF token"))
    }
    fn group(&mut self, depth: usize) -> Result<Vec<Node>> {
        if depth > 64 {
            return Err(invalid("Steam VDF nesting limit"));
        }
        let mut out = Vec::new();
        loop {
            self.skip();
            match self.s.as_bytes().get(self.i) {
                None if depth == 0 => break,
                Some(b'}') if depth > 0 => {
                    self.i += 1;
                    break;
                }
                _ => (),
            }
            let key = self.quoted()?;
            self.skip();
            let (value, children) = if self.s[self.i..].starts_with('{') {
                self.i += 1;
                let start = self.i;
                let items = self.group(depth + 1)?;
                (start..self.i - 1, Some(items))
            } else {
                (self.quoted()?, None)
            };
            out.push(Node {
                key,
                value,
                children,
            });
        }
        Ok(out)
    }
}
fn parse(s: &str) -> Result<Vec<Node>> {
    Parser {
        s,
        i: if s.starts_with('\u{feff}') { 3 } else { 0 },
    }
    .group(0)
}
fn find<'a>(s: &str, items: &'a [Node], key: &str) -> Result<Option<&'a Node>> {
    let mut hits = items
        .iter()
        .filter(|n| s[n.key.clone()].eq_ignore_ascii_case(key));
    let n = hits.next();
    if hits.next().is_some() {
        return Err(invalid("Ambiguous Steam VDF setting"));
    }
    Ok(n)
}
pub fn get<'a>(s: &'a str, path: &str) -> Result<Option<&'a str>> {
    let nodes = parse(s)?;
    let mut level = &nodes[..];
    let mut parts = path.split('/').peekable();
    while let Some(k) = parts.next() {
        let Some(n) = find(s, level, k)? else {
            return Ok(None);
        };
        if parts.peek().is_none() && n.children.is_none() {
            return Ok(Some(&s[n.value.clone()]));
        }
        level = n
            .children
            .as_deref()
            .ok_or_else(|| invalid("Invalid Steam VDF section"))?;
    }
    Err(invalid("Expected scalar setting"))
}
pub fn set(s: &mut String, path: &str, value: &str) -> Result<()> {
    let nodes = parse(s)?;
    let mut level = &nodes[..];
    let mut end = s.len();
    let parts: Vec<_> = path.split('/').collect();
    for (i, k) in parts.iter().enumerate() {
        if let Some(n) = find(s, level, k)? {
            if i == parts.len() - 1 {
                if n.children.is_some() {
                    return Err(invalid("Steam setting is a section"));
                }
                if &s[n.value.clone()] != value {
                    s.replace_range(n.value.clone(), value)
                }
                return Ok(());
            }
            end = n.value.end;
            level = n
                .children
                .as_deref()
                .ok_or_else(|| invalid("Expected Steam section"))?;
        } else {
            let mut text = format!("\"{value}\"");
            for (j, key) in parts.iter().enumerate().skip(i).rev() {
                text = format!("\"{key}\"\t{text}");
                if j != i {
                    text = format!("{{\n{text}\n}}")
                }
            }
            s.insert_str(end, &format!("\n{text}\n"));
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_unrelated_bytes() {
        let keep = r#""42" { "LaunchOptions" "a \"b\" %command%" "name" "custom" } // keep"#;
        let mut s = format!("\"Steam\" {{\n{keep}\n}}");
        set(&mut s, "steam/0/name", "new").unwrap();
        let first = s.clone();
        set(&mut s, "steam/0/name", "new").unwrap();
        assert_eq!(s, first);
        assert!(s.contains(keep));
        assert_eq!(get(&s, "Steam/0/name").unwrap(), Some("new"));
    }
    #[test]
    fn fails_closed() {
        for bad in [r#""a" {"#, r#""a" "v" "A" "b""#, r#""a" "oops"#] {
            assert!(set(&mut bad.to_owned(), "a", "1").is_err())
        }
    }
}
