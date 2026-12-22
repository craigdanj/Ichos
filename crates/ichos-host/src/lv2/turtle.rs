//! A Turtle (RDF) reader for LV2 bundles: prefixes, base IRIs, prefixed
//! names, blank nodes and lists, literals of every kind, and comments.
//! Enough for the files plugins ship; not a validating parser.

use std::collections::HashMap;

/// A node in the graph.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Term {
    Iri(String),
    Blank(u32),
    /// A literal's lexical form (language tags and datatypes are dropped).
    Literal(String),
}

impl Term {
    pub(crate) fn iri(&self) -> Option<&str> {
        match self {
            Term::Iri(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Term::Literal(s) | Term::Iri(s) => Some(s),
            Term::Blank(_) => None,
        }
    }

    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            Term::Literal(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

pub(crate) const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub(crate) const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// Triples read from one or more files.
#[derive(Debug, Default)]
pub(crate) struct Graph {
    triples: Vec<(Term, String, Term)>,
    next_blank: u32,
}

impl Graph {
    /// Reads `text`, with relative IRIs resolved against `base`.
    pub(crate) fn read(&mut self, text: &str, base: &str) -> Result<(), String> {
        let mut p = Parser {
            s: text.as_bytes(),
            at: 0,
            base: base.to_owned(),
            prefixes: HashMap::new(),
            graph: self,
        };
        p.document().map_err(|e| {
            let line = text[..p.at.min(text.len())].matches('\n').count() + 1;
            format!("line {line}: {e}")
        })
    }

    /// Every object of `subject predicate ?`.
    pub(crate) fn objects<'a>(
        &'a self,
        subject: &Term,
        predicate: &str,
    ) -> impl Iterator<Item = &'a Term> + use<'a> {
        let (subject, predicate) = (subject.clone(), predicate.to_owned());
        self.triples
            .iter()
            .filter(move |(s, p, _)| *s == subject && *p == predicate)
            .map(|(_, _, o)| o)
    }

    pub(crate) fn object(&self, subject: &Term, predicate: &str) -> Option<&Term> {
        self.triples
            .iter()
            .find(|(s, p, _)| s == subject && p == predicate)
            .map(|(_, _, o)| o)
    }

    /// Every subject of `? predicate object`.
    pub(crate) fn subjects<'a>(
        &'a self,
        predicate: &str,
        object: &Term,
    ) -> impl Iterator<Item = &'a Term> + use<'a> {
        let (predicate, object) = (predicate.to_owned(), object.clone());
        self.triples
            .iter()
            .filter(move |(_, p, o)| *p == predicate && *o == object)
            .map(|(s, _, _)| s)
    }

    pub(crate) fn has(&self, subject: &Term, predicate: &str, object: &Term) -> bool {
        self.triples
            .iter()
            .any(|(s, p, o)| s == subject && p == predicate && o == object)
    }

    fn blank(&mut self) -> Term {
        self.next_blank += 1;
        Term::Blank(self.next_blank)
    }
}

struct Parser<'a, 'g> {
    s: &'a [u8],
    at: usize,
    base: String,
    prefixes: HashMap<String, String>,
    graph: &'g mut Graph,
}

type R<T> = Result<T, String>;

impl Parser<'_, '_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() {
                self.at += 1;
            } else if c == b'#' {
                while self.peek().is_some_and(|c| c != b'\n') {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.skip_space();
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8) -> R<()> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("expected '{}'", c as char))
        }
    }

    fn keyword(&mut self, word: &str, case_insensitive: bool) -> bool {
        self.skip_space();
        let end = self.at + word.len();
        let Some(found) = self.s.get(self.at..end) else {
            return false;
        };
        let same = if case_insensitive {
            found.eq_ignore_ascii_case(word.as_bytes())
        } else {
            found == word.as_bytes()
        };
        let boundary = self
            .s
            .get(end)
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_' || *c == b':'));
        if same && boundary {
            self.at = end;
            true
        } else {
            false
        }
    }

    fn document(&mut self) -> R<()> {
        loop {
            self.skip_space();
            if self.peek().is_none() {
                return Ok(());
            }
            if self.keyword("@prefix", false) {
                self.prefix()?;
                self.expect(b'.')?;
            } else if self.keyword("@base", false) {
                self.base = self.iri_ref()?;
                self.expect(b'.')?;
            } else if self.keyword("PREFIX", true) {
                self.prefix()?;
            } else if self.keyword("BASE", true) {
                self.base = self.iri_ref()?;
            } else {
                self.triples()?;
                self.expect(b'.')?;
            }
        }
    }

    fn prefix(&mut self) -> R<()> {
        self.skip_space();
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c != b':' && !c.is_ascii_whitespace())
        {
            self.at += 1;
        }
        let name = String::from_utf8_lossy(&self.s[start..self.at]).into_owned();
        self.expect(b':')?;
        let iri = self.iri_ref()?;
        self.prefixes.insert(name, iri);
        Ok(())
    }

    fn triples(&mut self) -> R<()> {
        self.skip_space();
        let subject = match self.peek() {
            Some(b'[') => {
                self.at += 1;
                let node = self.graph.blank();
                if !self.eat(b']') {
                    self.predicates(&node)?;
                    self.expect(b']')?;
                }
                // `[ ... ] .` on its own is allowed
                self.skip_space();
                if self.peek() == Some(b'.') {
                    return Ok(());
                }
                node
            }
            Some(b'(') => self.collection()?,
            _ => self.resource()?,
        };
        self.predicates(&subject)
    }

    fn predicates(&mut self, subject: &Term) -> R<()> {
        loop {
            let verb = if self.keyword("a", false) {
                RDF_TYPE.to_owned()
            } else {
                match self.resource()? {
                    Term::Iri(i) => i,
                    _ => return Err("a predicate must be an IRI".into()),
                }
            };
            loop {
                let object = self.object()?;
                self.graph
                    .triples
                    .push((subject.clone(), verb.clone(), object));
                if !self.eat(b',') {
                    break;
                }
            }
            if !self.eat(b';') {
                return Ok(());
            }
            while self.eat(b';') {}
            self.skip_space();
            if matches!(self.peek(), Some(b'.') | Some(b']') | None) {
                return Ok(());
            }
        }
    }

    fn object(&mut self) -> R<Term> {
        self.skip_space();
        match self.peek() {
            Some(b'[') => {
                self.at += 1;
                let node = self.graph.blank();
                if !self.eat(b']') {
                    self.predicates(&node)?;
                    self.expect(b']')?;
                }
                Ok(node)
            }
            Some(b'(') => self.collection(),
            Some(b'"') | Some(b'\'') => self.literal(),
            Some(c) if c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.' => {
                let start = self.at;
                self.at += 1;
                while self.peek().is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'-' | b'+')
                }) {
                    self.at += 1;
                }
                // a trailing '.' ends the statement
                if self.at > start + 1 && self.s[self.at - 1] == b'.' {
                    self.at -= 1;
                }
                Ok(Term::Literal(
                    String::from_utf8_lossy(&self.s[start..self.at]).into_owned(),
                ))
            }
            _ if self.keyword("true", false) => Ok(Term::Literal("true".into())),
            _ if self.keyword("false", false) => Ok(Term::Literal("false".into())),
            _ => self.resource(),
        }
    }

    fn collection(&mut self) -> R<Term> {
        self.expect(b'(')?;
        let nil = Term::Iri(format!("{RDF}nil"));
        let mut items = Vec::new();
        while !self.eat(b')') {
            if self.peek().is_none() {
                return Err("an unclosed list".into());
            }
            items.push(self.object()?);
        }
        let mut rest = nil;
        for item in items.into_iter().rev() {
            let node = self.graph.blank();
            self.graph
                .triples
                .push((node.clone(), format!("{RDF}first"), item));
            self.graph
                .triples
                .push((node.clone(), format!("{RDF}rest"), rest));
            rest = node;
        }
        Ok(rest)
    }

    fn literal(&mut self) -> R<Term> {
        let quote = self.peek().ok_or("expected a string")?;
        let long = self.s.get(self.at..self.at + 3) == Some(&[quote; 3][..]);
        self.at += if long { 3 } else { 1 };
        let mut out = Vec::new();
        loop {
            let c = self.peek().ok_or("an unclosed string")?;
            if long {
                if self.s.get(self.at..self.at + 3) == Some(&[quote; 3][..]) {
                    self.at += 3;
                    break;
                }
            } else if c == quote {
                self.at += 1;
                break;
            } else if c == b'\n' {
                return Err("a line break in a string".into());
            }
            if c == b'\\' {
                self.at += 1;
                let e = self.peek().ok_or("an unclosed string")?;
                self.at += 1;
                match e {
                    b't' => out.push(b'\t'),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'u' | b'U' => {
                        let n = if e == b'u' { 4 } else { 8 };
                        let hex = self
                            .s
                            .get(self.at..self.at + n)
                            .and_then(|h| std::str::from_utf8(h).ok())
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                            .and_then(char::from_u32)
                            .ok_or("a bad \\u escape")?;
                        self.at += n;
                        let mut b = [0; 4];
                        out.extend_from_slice(hex.encode_utf8(&mut b).as_bytes());
                    }
                    other => out.push(other),
                }
                continue;
            }
            out.push(c);
            self.at += 1;
        }
        // a language tag or a datatype
        if self.peek() == Some(b'@') {
            self.at += 1;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                self.at += 1;
            }
        } else if self.s.get(self.at..self.at + 2) == Some(b"^^") {
            self.at += 2;
            self.resource()?;
        }
        Ok(Term::Literal(String::from_utf8_lossy(&out).into_owned()))
    }

    /// An IRI, a prefixed name or a blank node label.
    fn resource(&mut self) -> R<Term> {
        self.skip_space();
        match self.peek() {
            Some(b'<') => Ok(Term::Iri(self.iri_ref()?)),
            Some(b'_') if self.s.get(self.at + 1) == Some(&b':') => {
                self.at += 2;
                let label = self.name();
                // the same label means the same node within a document
                let key = format!("_:{label}");
                let id = match self.prefixes.get(&key) {
                    Some(id) => id.parse().unwrap_or(0),
                    None => {
                        let Term::Blank(id) = self.graph.blank() else {
                            unreachable!()
                        };
                        self.prefixes.insert(key, id.to_string());
                        id
                    }
                };
                Ok(Term::Blank(id))
            }
            Some(_) => {
                let prefix = self.name();
                if self.peek() != Some(b':') {
                    return Err(format!("unexpected '{prefix}'"));
                }
                self.at += 1;
                let local = self.name();
                let ns = self
                    .prefixes
                    .get(&prefix)
                    .ok_or_else(|| format!("unknown prefix '{prefix}:'"))?;
                Ok(Term::Iri(format!("{ns}{local}")))
            }
            None => Err("unexpected end of file".into()),
        }
    }

    /// The characters of a name, with `\` escapes removed; a trailing `.`
    /// is left to end the statement.
    fn name(&mut self) -> String {
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            let more = c.is_ascii_alphanumeric()
                || matches!(c, b'_' | b'-' | b'.' | b'%')
                || c >= 0x80
                || (c == b':' && !out.is_empty());
            if c == b'\\' {
                if let Some(&e) = self.s.get(self.at + 1) {
                    out.push(e);
                    self.at += 2;
                    continue;
                }
            }
            if !more || c == b':' {
                break;
            }
            out.push(c);
            self.at += 1;
        }
        while out.last() == Some(&b'.') {
            out.pop();
            self.at -= 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn iri_ref(&mut self) -> R<String> {
        self.expect(b'<')?;
        let start = self.at;
        while self.peek().is_some_and(|c| c != b'>') {
            self.at += 1;
        }
        if self.peek().is_none() {
            return Err("an unclosed IRI".into());
        }
        let iri = String::from_utf8_lossy(&self.s[start..self.at]).into_owned();
        self.at += 1;
        Ok(resolve(&self.base, &iri))
    }
}

/// `iri` resolved against `base` (enough for the relative file names
/// bundles use).
pub(crate) fn resolve(base: &str, iri: &str) -> String {
    let has_scheme = iri.split_once(':').is_some_and(|(s, _)| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c))
    });
    if has_scheme {
        return iri.to_owned();
    }
    if iri.is_empty() {
        return base.to_owned();
    }
    if let Some(frag) = iri.strip_prefix('#') {
        let base = base.split('#').next().unwrap_or(base);
        return format!("{base}#{frag}");
    }
    if iri.starts_with('/') {
        // keep the scheme and authority
        if let Some(i) = base.find("://") {
            let rest = &base[i + 3..];
            let auth = rest.find('/').unwrap_or(rest.len());
            return format!("{}{}", &base[..i + 3 + auth], iri);
        }
        return iri.to_owned();
    }
    let dir = base.rfind('/').map_or("", |i| &base[..=i]);
    format!("{dir}{iri}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_bundles_write() {
        let mut g = Graph::default();
        g.read(
            r#"
            @prefix lv2: <http://lv2plug.in/ns/lv2core#> .
            @prefix doap: <http://usefulinc.com/ns/doap#> .
            PREFIX foaf: <http://xmlns.com/foaf/0.1/>
            # a comment
            <plug> a lv2:Plugin , lv2:InstrumentPlugin ;
                lv2:binary <plug.so> ;
                doap:name "A \"quoted\" name"@en ;
                doap:maintainer [ foaf:name """Many
lines""" ] ;
                lv2:port [
                    lv2:index 0 ; lv2:default -1.5e1 ; lv2:symbol "gain" ;
                ] , [ lv2:index 1 ; lv2:minimum 3.0 ] ;
                lv2:list ( 1 2 ) ;
                lv2:toggle true .
            _:x lv2:name "blank" .
            _:x lv2:index 7 .
            "#,
            "file:///bundles/a.lv2/manifest.ttl",
        )
        .unwrap();
        let plug = Term::Iri("file:///bundles/a.lv2/plug".into());
        let lv2 = |s: &str| format!("http://lv2plug.in/ns/lv2core#{s}");
        assert!(g.has(&plug, RDF_TYPE, &Term::Iri(lv2("InstrumentPlugin"))));
        assert_eq!(
            g.object(&plug, &lv2("binary")).and_then(Term::iri),
            Some("file:///bundles/a.lv2/plug.so")
        );
        assert_eq!(
            g.object(&plug, "http://usefulinc.com/ns/doap#name")
                .and_then(Term::text),
            Some("A \"quoted\" name")
        );
        let who = g
            .object(&plug, "http://usefulinc.com/ns/doap#maintainer")
            .unwrap();
        assert_eq!(
            g.object(who, "http://xmlns.com/foaf/0.1/name")
                .and_then(Term::text),
            Some("Many\nlines")
        );
        let ports: Vec<_> = g.objects(&plug, &lv2("port")).collect();
        assert_eq!(ports.len(), 2);
        assert_eq!(
            g.object(ports[0], &lv2("default")).and_then(Term::number),
            Some(-15.0)
        );
        assert_eq!(
            g.object(ports[1], &lv2("minimum")).and_then(Term::number),
            Some(3.0)
        );
        let blank: Vec<_> = g
            .subjects(&lv2("name"), &Term::Literal("blank".into()))
            .collect();
        assert_eq!(
            g.object(blank[0], &lv2("index")).and_then(Term::number),
            Some(7.0)
        );
    }

    #[test]
    fn errors_say_where() {
        let mut g = Graph::default();
        let e = g
            .read("@prefix a: <x> .\n\n<s> b:c <o> .", "file:///x")
            .unwrap_err();
        assert!(e.starts_with("line 3"), "{e}");
    }

    #[test]
    fn relative_iris() {
        let base = "file:///b/x.lv2/manifest.ttl";
        assert_eq!(resolve(base, "p.ttl"), "file:///b/x.lv2/p.ttl");
        assert_eq!(resolve(base, "#ui"), "file:///b/x.lv2/manifest.ttl#ui");
        assert_eq!(resolve(base, "urn:x:y"), "urn:x:y");
        assert_eq!(resolve(base, "/abs"), "file:///abs");
    }
}
