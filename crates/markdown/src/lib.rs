// SPDX-License-Identifier: MIT

mod change;
pub use change::{NoteChange, NoteChangePreview, NoteLinkUpdates};

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

mod rewrite;
pub use rewrite::{LinkEdit, rewrite_wikilinks};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wikilink<'a> {
    pub destination: &'a str,
    pub note: &'a str,
    pub fragment: Option<&'a str>,
    pub label: &'a str,
}

impl<'a> Wikilink<'a> {
    pub fn parse(markup: &'a str) -> Option<Self> {
        let inner = markup.strip_prefix("[[")?.strip_suffix("]]")?;
        let (target, alias) = inner.split_once('|').unwrap_or((inner, ""));
        let destination = target.trim();
        let (note, fragment) = match destination.find(['#', '^']) {
            Some(i) => {
                let suffix = &destination[i..];
                let fragment = suffix.strip_prefix('#').unwrap_or(suffix).trim();
                (
                    destination[..i].trim(),
                    (!fragment.is_empty()).then_some(fragment),
                )
            }
            None => (destination, None),
        };
        if note.is_empty() && fragment.is_none() {
            return None;
        }
        let label = if alias.trim().is_empty() {
            destination
        } else {
            alias.trim()
        };
        Some(Self {
            destination,
            note,
            fragment,
            label,
        })
    }
}

pub fn wikilinks(content: &str) -> impl Iterator<Item = Wikilink<'_>> {
    wikilink_spans(content).map(|(_, link)| link)
}

fn wikilink_spans(content: &str) -> impl Iterator<Item = (Range<usize>, Wikilink<'_>)> {
    let parser = content.contains("[[").then(|| {
        Parser::new_ext(
            content,
            Options::ENABLE_WIKILINKS
                | Options::ENABLE_TABLES
                | Options::ENABLE_STRIKETHROUGH
                | Options::ENABLE_TASKLISTS,
        )
        .into_offset_iter()
    });
    parser
        .into_iter()
        .flatten()
        .filter_map(|(event, range)| match event {
            Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { .. },
                ..
            }) => Wikilink::parse(&content[range.clone()]).map(|link| (range, link)),
            _ => None,
        })
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Basename,
    Title,
    Path,
}

pub struct LinkIndex<'a> {
    exact: HashSet<&'a str>,
    names: HashMap<String, (Priority, Option<&'a str>)>,
}

impl<'a> LinkIndex<'a> {
    pub fn new(notes: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut index = Self {
            exact: HashSet::new(),
            names: HashMap::new(),
        };
        for (slug, title) in notes {
            index.exact.insert(slug);
            index.add(slug, slug, Priority::Path);
            index.add(title, slug, Priority::Title);
            if let Some((_, name)) = slug.rsplit_once('/') {
                index.add(name, slug, Priority::Basename);
            }
        }
        index
    }

    fn add(&mut self, name: &str, slug: &'a str, priority: Priority) {
        let key = name.trim().to_lowercase();
        let entry = self.names.entry(key).or_insert((priority, Some(slug)));
        if priority > entry.0 {
            *entry = (priority, Some(slug));
        } else if priority == entry.0 && entry.1 != Some(slug) {
            entry.1 = None;
        }
    }

    /// Prefer explicit paths over titles and basenames. Ambiguous names stay unresolved.
    pub fn resolve(&self, target: &str) -> Option<&'a str> {
        let target = target.trim();
        if target.is_empty() {
            return None;
        }
        if let Some(slug) = self.exact.get(target) {
            return Some(slug);
        }
        let name = target
            .rsplit_once('.')
            .filter(|(_, ext)| ext.eq_ignore_ascii_case("md"))
            .map_or(target, |(stem, _)| stem);
        self.exact
            .get(name)
            .copied()
            .or_else(|| self.names.get(&name.to_lowercase())?.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_keep_fragments_and_aliases_outside_code_and_embeds() {
        let md = "[[ folder/Plan.md#Сроки | Сюда ]] [[#^шаг-1]] [[Note^id| ]]\n\n`[[code]]` ![[photo.png]]\n\n```\n[[example]]\n```";
        let links: Vec<_> = wikilinks(md).collect();
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].note, "folder/Plan.md");
        assert_eq!(links[0].fragment, Some("Сроки"));
        assert_eq!(links[0].label, "Сюда");
        assert_eq!(links[1].note, "");
        assert_eq!(links[1].fragment, Some("^шаг-1"));
        assert_eq!(links[2].fragment, Some("^id"));
        assert_eq!(links[2].label, "Note^id");
    }

    #[test]
    fn resolution_is_independent_of_directory_order() {
        let notes = [
            ("one/plan", "План"),
            ("two/plan", "План"),
            ("План", "Root"),
            ("two/log", "Журнал"),
        ];
        for index in [
            LinkIndex::new(notes),
            LinkIndex::new(notes.into_iter().rev()),
        ] {
            assert_eq!(index.resolve("план"), Some("План"));
            assert_eq!(index.resolve("ПЛАН.MD"), Some("План"));
            assert_eq!(index.resolve("plan"), None);
            assert_eq!(index.resolve("one/plan.md"), Some("one/plan"));
            assert_eq!(index.resolve("LOG"), Some("two/log"));
            assert_eq!(index.resolve("ЖУРНАЛ"), Some("two/log"));
            assert_eq!(index.resolve(""), None);
        }
    }
}
