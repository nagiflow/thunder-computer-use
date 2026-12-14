//! Platform-neutral UI tree: pruning, rendering with stable element IDs, and diffs.
//!
//! The rendered format matches what computer-use models are used to:
//! `<indent><id> <role> (<flags>) <title>, Description: .., Value: .., ...`

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::hash::Hash;

#[derive(Debug, Clone)]
pub struct Node<H> {
    pub handle: Option<H>,
    /// Raw role, e.g. `AXButton`. Used by pruning rules.
    pub raw_role: String,
    /// Human role shown to the model, e.g. `button`.
    pub role: String,
    pub title: String,
    pub description: String,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    pub url: Option<String>,
    pub identifier: Option<String>,
    pub flags: Vec<&'static str>,
    pub actions: Vec<String>,
    pub children: Vec<Node<H>>,
}

impl<H> Default for Node<H> {
    fn default() -> Self {
        Node {
            handle: None,
            raw_role: String::new(),
            role: String::new(),
            title: String::new(),
            description: String::new(),
            value: None,
            placeholder: None,
            url: None,
            identifier: None,
            flags: vec![],
            actions: vec![],
            children: vec![],
        }
    }
}

const MAX_TEXT: usize = 600;

/// Trim, keep one element per line (newlines escaped), cap the length.
fn clip(s: &str) -> String {
    let s = s.trim();
    let mut out = String::with_capacity(s.len().min(MAX_TEXT + 8));
    for (i, c) in s.chars().enumerate() {
        if i == MAX_TEXT {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Drop scheme and `www.` like the reference runtime does, to save tokens.
pub fn shorten_url(url: &str) -> String {
    let u = url.split_once("://").map_or(url, |(_, rest)| rest);
    let u = u.strip_prefix("www.").unwrap_or(u);
    clip(u.strip_suffix('/').filter(|s| !s.contains('/')).map_or(u, |s| s))
}

const GROUPISH: &[&str] = &["AXGroup", "AXUnknown", "AXSplitGroup", "AXLayoutArea", "AXLayoutItem", ""];

impl<H> Node<H> {
    fn has_text(&self) -> bool {
        !self.title.is_empty()
            || !self.description.is_empty()
            || self.value.as_deref().is_some_and(|v| !v.is_empty())
            || self.placeholder.is_some()
    }

    fn is_interactive(&self) -> bool {
        !matches!(self.raw_role.as_str(), "AXGroup" | "AXUnknown" | "AXStaticText" | "AXImage" | "AXSplitGroup" | "AXScrollArea" | "")
            || !self.actions.is_empty()
    }

    fn is_meaningful(&self) -> bool {
        self.has_text() || self.is_interactive() || self.identifier.is_some()
    }

    /// Prune non-descriptive subtrees and flatten wrapper groups. Returns the nodes
    /// that replace `self` in its parent: none, itself, or its promoted children.
    pub fn prune(self) -> Vec<Node<H>> {
        let mut me = self;
        let kids = std::mem::take(&mut me.children);
        me.children = kids.into_iter().flat_map(Node::prune).collect();

        // A text child that only repeats the parent's label adds nothing.
        let label = if me.title.is_empty() { me.description.clone() } else { me.title.clone() };
        if !label.is_empty() {
            me.children.retain(|c| {
                !(c.raw_role == "AXStaticText" && c.children.is_empty() && (c.value.as_deref() == Some(&label) || c.title == label))
            });
        }
        let groupish = GROUPISH.contains(&me.raw_role.as_str());
        // A group labelled exactly like one of its children repeats that child's label.
        if groupish && !me.title.is_empty() && me.children.iter().any(|c| c.title == me.title || c.description == me.title) {
            me.title.clear();
        }
        if groupish && !me.has_text() && me.identifier.is_none() && me.actions.is_empty() {
            // Wrapper with no meaning of its own: its children take its place.
            return me.children;
        }
        if me.children.is_empty() && !me.is_meaningful() {
            return vec![];
        }
        if me.raw_role == "AXImage" && !me.has_text() && me.children.is_empty() {
            return vec![];
        }
        vec![me]
    }

    /// Prune a root: always keeps the root node itself.
    pub fn prune_root(self) -> Node<H> {
        let mut me = self;
        let kids = std::mem::take(&mut me.children);
        me.children = kids.into_iter().flat_map(Node::prune).collect();
        me
    }

    fn line_body(&self) -> String {
        let mut s = String::new();
        s.push_str(&self.role);
        if !self.flags.is_empty() {
            let _ = write!(s, " ({})", self.flags.join(", "));
        }
        let mut first = true;
        let mut field = |s: &mut String, name: &str, v: &str| {
            if first && name.is_empty() {
                let _ = write!(s, " {v}");
            } else {
                let _ = write!(s, "{}{name}: {v}", if first { " " } else { ", " });
            }
            first = false;
        };
        if !self.title.is_empty() {
            field(&mut s, "", &clip(&self.title));
        }
        if !self.description.is_empty() && self.description != self.title {
            field(&mut s, "Description", &clip(&self.description));
        }
        if let Some(v) = self.value.as_deref().filter(|v| !v.is_empty() && *v != self.title) {
            field(&mut s, "Value", &clip(v));
        }
        if let Some(v) = &self.placeholder {
            field(&mut s, "Placeholder", &clip(v));
        }
        if let Some(v) = &self.url {
            field(&mut s, "URL", &shorten_url(v));
        }
        if let Some(v) = &self.identifier {
            field(&mut s, "ID", &clip(v));
        }
        if !self.actions.is_empty() {
            field(&mut s, "Secondary Actions", &self.actions.join(", "));
        }
        s
    }
}

/// One rendered element.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub id: u32,
    pub depth: usize,
    pub body: String,
}

impl Line {
    pub fn text(&self) -> String {
        format!("{}{} {}", "\t".repeat(self.depth), self.id, self.body)
    }
}

/// Keeps element IDs stable across captures: the same live element keeps its ID,
/// new elements get the next free one.
pub struct IdMap<H> {
    ids: HashMap<H, u32>,
    pub handles: BTreeMap<u32, H>,
    next: u32,
}

impl<H: Eq + Hash + Clone> Default for IdMap<H> {
    fn default() -> Self {
        Self { ids: HashMap::new(), handles: BTreeMap::new(), next: 0 }
    }
}

impl<H: Eq + Hash + Clone> IdMap<H> {
    fn id_for(&mut self, h: &Option<H>) -> u32 {
        if let Some(h) = h
            && let Some(id) = self.ids.get(h)
        {
            return *id;
        }
        let id = self.next;
        self.next += 1;
        if let Some(h) = h {
            self.ids.insert(h.clone(), id);
        }
        id
    }

    /// Render `root` to lines and remember which handle each ID points at.
    /// IDs of elements that disappeared are forgotten.
    pub fn render(&mut self, root: &Node<H>) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut seen = BTreeMap::new();
        self.walk(root, 0, &mut lines, &mut seen);
        self.ids.retain(|_, id| seen.contains_key(id));
        self.handles = seen;
        lines
    }

    fn walk(&mut self, n: &Node<H>, depth: usize, out: &mut Vec<Line>, seen: &mut BTreeMap<u32, H>) {
        let mut id = self.id_for(&n.handle);
        // Two nodes that share one handle (rare: AX returns the same element twice) get distinct IDs.
        if seen.contains_key(&id) {
            id = self.next;
            self.next += 1;
        }
        if let Some(h) = &n.handle {
            seen.insert(id, h.clone());
        }
        out.push(Line { id, depth, body: n.line_body() });
        for c in &n.children {
            self.walk(c, depth + 1, out, seen);
        }
    }

    pub fn find(&self, h: &H) -> Option<u32> {
        self.ids.get(h).copied()
    }
}

pub fn render_full(header: &str, lines: &[Line], footer: &str) -> String {
    let mut s = String::with_capacity(lines.len() * 48);
    s.push_str(header);
    s.push('\n');
    for l in lines {
        s.push_str(&l.text());
        s.push('\n');
    }
    s.push_str(footer);
    s
}

pub const DIFF_HEADER: &str = "The following is a diff from the previous accessibility tree with ~ and + representing changed and added elements, respectively. Removed elements are summarized by ID range.";

/// Diff two renders. None when nothing changed.
pub fn diff(prev: &[Line], cur: &[Line]) -> Option<String> {
    let old: HashMap<u32, &Line> = prev.iter().map(|l| (l.id, l)).collect();
    let new_ids: std::collections::HashSet<u32> = cur.iter().map(|l| l.id).collect();
    let mut out = String::new();
    for l in cur {
        match old.get(&l.id) {
            None => {
                let _ = writeln!(out, "+ {}", l.text());
            }
            Some(o) if o.body != l.body || o.depth != l.depth => {
                let _ = writeln!(out, "~ {}", l.text());
            }
            _ => {}
        }
    }
    let mut removed: Vec<u32> = prev.iter().map(|l| l.id).filter(|id| !new_ids.contains(id)).collect();
    removed.sort_unstable();
    if !removed.is_empty() {
        let _ = writeln!(out, "Removed element IDs: {}", ranges(&removed));
    }
    (!out.is_empty()).then_some(out)
}

fn ranges(ids: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < ids.len() {
        let start = ids[i];
        let mut end = start;
        while i + 1 < ids.len() && ids[i + 1] == end + 1 {
            i += 1;
            end = ids[i];
        }
        parts.push(if start == end { start.to_string() } else { format!("{start}-{end}") });
        i += 1;
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(handle: u32, raw: &str, role: &str, title: &str, kids: Vec<Node<u32>>) -> Node<u32> {
        Node { handle: Some(handle), raw_role: raw.into(), role: role.into(), title: title.into(), children: kids, ..Default::default() }
    }

    #[test]
    fn prune_collapses_and_drops() {
        let tree = n(
            1,
            "AXWindow",
            "standard window",
            "Doc",
            vec![
                n(2, "AXGroup", "container", "", vec![n(3, "AXGroup", "container", "", vec![n(4, "AXButton", "button", "OK", vec![])])]),
                n(5, "AXGroup", "container", "", vec![]),
                n(6, "AXButton", "button", "Save", vec![n(7, "AXStaticText", "text", "Save", vec![])]),
            ],
        );
        let p = tree.prune_root();
        let mut ids = IdMap::default();
        let lines = ids.render(&p);
        let text: Vec<String> = lines.iter().map(Line::text).collect();
        assert_eq!(text, vec!["0 standard window Doc", "\t1 button OK", "\t2 button Save"]);
        // A labelled group around a same-labelled button collapses to the button.
        let g = n(
            1,
            "AXWindow",
            "standard window",
            "W",
            vec![n(
                2,
                "AXGroup",
                "group",
                "Chat",
                vec![n(3, "AXButton", "button", "Chat", vec![]), n(4, "AXButton", "button", "Pin", vec![])],
            )],
        );
        let lines = IdMap::default().render(&g.prune_root());
        assert_eq!(lines.iter().map(Line::text).collect::<Vec<_>>(), vec!["0 standard window W", "\t1 button Chat", "\t2 button Pin"]);
    }

    #[test]
    fn ids_are_stable_and_diff_works() {
        let mut ids = IdMap::default();
        let a = n(
            1,
            "AXWindow",
            "standard window",
            "W",
            vec![n(2, "AXButton", "button", "A", vec![]), n(3, "AXButton", "button", "B", vec![]), n(4, "AXButton", "button", "C", vec![])],
        );
        let l1 = ids.render(&a);
        let b = n(
            1,
            "AXWindow",
            "standard window",
            "W",
            vec![n(2, "AXButton", "button", "A2", vec![]), n(9, "AXButton", "button", "New", vec![])],
        );
        let l2 = ids.render(&b);
        assert_eq!(l2[1].id, 1, "same handle keeps id");
        assert_eq!(l2[2].id, 4, "new handle gets next id");
        let d = diff(&l1, &l2).unwrap();
        assert_eq!(d, "~ \t1 button A2\n+ \t4 button New\nRemoved element IDs: 2-3\n");
        assert!(diff(&l2, &l2).is_none());
        assert_eq!(ranges(&[1, 2, 3, 5, 7, 8]), "1-3, 5, 7-8");
    }

    #[test]
    fn line_format() {
        let mut node = n(1, "AXTextField", "text field", "Address", vec![]);
        node.flags = vec!["settable"];
        node.value = Some("example.com".into());
        node.placeholder = Some("Search".into());
        node.url = Some("https://www.example.com/a/b".into());
        assert_eq!(node.line_body(), "text field (settable) Address, Value: example.com, Placeholder: Search, URL: example.com/a/b");
        assert_eq!(shorten_url("https://www.instagram.com/"), "instagram.com");
    }

    #[test]
    fn shorten_url_keeps_paths() {
        assert_eq!(shorten_url("http://example.com/a/"), "example.com/a/");
        assert_eq!(shorten_url("example.com"), "example.com");
        assert_eq!(shorten_url("file:///tmp/x"), "/tmp/x");
    }

    #[test]
    fn clip_escapes_and_caps() {
        assert_eq!(clip("  a\nb\r\tc  "), "a\\nb c");
        let long = "é".repeat(MAX_TEXT + 5);
        let c = clip(&long);
        assert_eq!(c.chars().count(), MAX_TEXT + 1);
        assert!(c.ends_with('…'));
        assert_eq!(clip(&"x".repeat(MAX_TEXT)), "x".repeat(MAX_TEXT));
    }

    #[test]
    fn line_body_skips_repeats() {
        let mut b = n(1, "AXButton", "button", "OK", vec![]);
        b.description = "OK".into();
        b.value = Some("OK".into());
        assert_eq!(b.line_body(), "button OK");
        let mut t = n(1, "AXStaticText", "text", "", vec![]);
        t.value = Some("hello".into());
        t.identifier = Some("greeting".into());
        t.actions = vec!["Show Menu".into(), "Raise".into()];
        assert_eq!(t.line_body(), "text Value: hello, ID: greeting, Secondary Actions: Show Menu, Raise");
        let mut e = n(1, "AXTextField", "text field", "", vec![]);
        e.value = Some(String::new());
        assert_eq!(e.line_body(), "text field");
        assert_eq!(Line { id: 7, depth: 2, body: "x".into() }.text(), "\t\t7 x");
    }

    #[test]
    fn prune_rules() {
        // A text child repeating its parent's label is dropped.
        let b = n(1, "AXWindow", "w", "W", vec![n(2, "AXButton", "button", "Go", vec![n(3, "AXStaticText", "text", "Go", vec![])])]);
        assert!(b.prune_root().children[0].children.is_empty());
        // Unlabelled images go; labelled ones stay.
        let mut img = n(2, "AXImage", "image", "", vec![]);
        assert!(img.clone().prune().is_empty());
        img.description = "logo".into();
        assert_eq!(img.prune().len(), 1);
        // A group with an identifier or actions keeps its place.
        let mut g = n(2, "AXGroup", "group", "", vec![n(3, "AXButton", "button", "X", vec![])]);
        g.identifier = Some("toolbar".into());
        assert_eq!(g.clone().prune()[0].raw_role, "AXGroup");
        g.identifier = None;
        assert_eq!(g.prune()[0].raw_role, "AXButton", "plain wrapper is flattened");
        // The root itself is never pruned.
        assert_eq!(n(1, "AXGroup", "group", "", vec![]).prune_root().raw_role, "AXGroup");
    }

    #[test]
    fn render_handles_duplicates_and_forgets_removed() {
        let mut ids = IdMap::default();
        let t = n(1, "AXWindow", "w", "W", vec![n(2, "AXButton", "button", "A", vec![]), n(2, "AXButton", "button", "A", vec![])]);
        let lines = ids.render(&t);
        assert_eq!(lines.iter().map(|l| l.id).collect::<Vec<_>>(), vec![0, 1, 2], "same handle twice gets distinct IDs");
        assert_eq!(ids.find(&2), Some(1));
        assert_eq!(ids.handles.get(&1), Some(&2));
        ids.render(&n(1, "AXWindow", "w", "W", vec![]));
        assert_eq!(ids.find(&2), None, "removed element's ID is forgotten");
        let none: Node<u32> = Node { role: "x".into(), ..Default::default() };
        let l = IdMap::default().render(&none);
        assert_eq!(l[0].id, 0);
    }

    #[test]
    fn render_full_and_diff_moves() {
        let lines = vec![Line { id: 0, depth: 0, body: "a".into() }, Line { id: 1, depth: 1, body: "b".into() }];
        assert_eq!(render_full("H", &lines, "F"), "H\n0 a\n\t1 b\nF");
        let moved = vec![Line { id: 0, depth: 0, body: "a".into() }, Line { id: 1, depth: 0, body: "b".into() }];
        assert_eq!(diff(&lines, &moved).unwrap(), "~ 1 b\n");
        assert_eq!(diff(&lines, &[]).unwrap(), "Removed element IDs: 0-1\n");
        assert_eq!(ranges(&[]), "");
        assert_eq!(ranges(&[4]), "4");
    }
}
