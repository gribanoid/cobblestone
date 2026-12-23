// SPDX-License-Identifier: MIT

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{LinkIndex, wikilink_spans};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkEdit {
    pub before: String,
    pub after: String,
    pub count: usize,
}

/// Rewrite only resolved references that would lose their target after a note change.
/// The preview groups identical edits in order of first appearance.
pub fn rewrite_wikilinks(
    content: &str,
    before: &LinkIndex<'_>,
    after: &LinkIndex<'_>,
    from: &str,
    to: &str,
) -> (String, Vec<LinkEdit>) {
    let mut rewritten = String::new();
    let mut cursor = 0;
    let mut edits = Vec::<LinkEdit>::new();
    let mut positions = HashMap::<&str, usize>::new();
    for (range, link) in wikilink_spans(content) {
        if before.resolve(link.note) != Some(from) || after.resolve(link.note) == Some(to) {
            continue;
        }
        let markup = &content[range.clone()];
        let index = *positions.entry(markup).or_insert_with(|| {
            let target = replacement(link.note, to, after);
            let start = markup.len() - markup[2..].trim_start().len();
            let mut updated = markup.to_owned();
            updated.replace_range(start..start + link.note.len(), &target);
            edits.push(LinkEdit {
                before: markup.to_owned(),
                after: updated,
                count: 0,
            });
            edits.len() - 1
        });
        let edit = &mut edits[index];
        edit.count += 1;
        rewritten.push_str(&content[cursor..range.start]);
        rewritten.push_str(&edit.after);
        cursor = range.end;
    }
    rewritten.push_str(&content[cursor..]);
    (rewritten, edits)
}

fn replacement(original: &str, to: &str, after: &LinkIndex<'_>) -> String {
    let extension = original
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("md"))
        .map_or("", |(stem, _)| &original[stem.len()..]);
    if !original.contains('/')
        && let Some((_, name)) = to.rsplit_once('/')
    {
        let short = format!("{name}{extension}");
        if after.resolve(&short) == Some(to) {
            return short;
        }
    }
    let full = format!("{to}{extension}");
    if after.resolve(&full) == Some(to) {
        full
    } else {
        to.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_targets_change_and_repeated_edits_keep_their_order() {
        let before = LinkIndex::new([("вход/Вчера", "План")]);
        let after = LinkIndex::new([("архив/Сегодня", "Сегодня")]);
        let markdown = "🪨 [[ПЛАН]]\r\n[[  вход/Вчера.MD  #^шаг-1  |  Вчера  ]] и [[ПЛАН]]\r\n[[Вчера^шаг|План]]";
        let (output, edits) =
            rewrite_wikilinks(markdown, &before, &after, "вход/Вчера", "архив/Сегодня");
        assert_eq!(
            output,
            "🪨 [[Сегодня]]\r\n[[  архив/Сегодня.MD  #^шаг-1  |  Вчера  ]] и [[Сегодня]]\r\n[[Сегодня^шаг|План]]"
        );
        assert_eq!(edits.len(), 3);
        assert_eq!(edits[0].before, "[[ПЛАН]]");
        assert_eq!(edits[0].after, "[[Сегодня]]");
        assert_eq!(edits[0].count, 2);
        assert_eq!(
            edits[1].after,
            "[[  архив/Сегодня.MD  #^шаг-1  |  Вчера  ]]"
        );
        assert_eq!(edits[1].count, 1);
        assert_eq!(edits[2].after, "[[Сегодня^шаг|План]]");
    }

    #[test]
    fn moves_keep_working_names_and_skip_markdown_examples() {
        let before = LinkIndex::new([("a/Plan", "Agenda")]);
        let after = LinkIndex::new([("b/Plan", "Agenda")]);
        let unchanged = "[[Plan]] [[Agenda#Intro]] [[#Intro]] [[Unknown]] ![[a/Plan]] `[[a/Plan]]` \\[[a/Plan]]\n\n```md\n[[a/Plan]]\n```\n\n    [[a/Plan]]\n";
        let input = format!("{unchanged}\n[[a/Plan.md|Plan]]");
        let (output, edits) = rewrite_wikilinks(&input, &before, &after, "a/Plan", "b/Plan");
        assert_eq!(output, format!("{unchanged}\n[[b/Plan.md|Plan]]"));
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].count, 1);
    }

    #[test]
    fn ambiguous_sources_are_untouched_and_shadowed_targets_use_full_paths() {
        let before = LinkIndex::new([
            ("a/Plan", "Agenda"),
            ("b/Plan", "Other"),
            ("Projects", "Projects"),
        ]);
        let after = LinkIndex::new([
            ("a/Projects", "Projects"),
            ("b/Plan", "Other"),
            ("Projects", "Projects"),
        ]);
        let (output, edits) = rewrite_wikilinks(
            "[[Plan]] [[b/Plan]] [[Agenda.md#Q2]] [[a/Plan]] [[Projects]]",
            &before,
            &after,
            "a/Plan",
            "a/Projects",
        );
        assert_eq!(
            output,
            "[[Plan]] [[b/Plan]] [[a/Projects.md#Q2]] [[a/Projects]] [[Projects]]"
        );
        assert_eq!(edits.len(), 2);
    }

    #[test]
    fn duplicate_titles_and_same_path_title_changes_are_resolved_by_identity() {
        let before = LinkIndex::new([("a/Plan", "Old"), ("b/Plan", "Old")]);
        let after = LinkIndex::new([("a/Plan", "New"), ("b/Plan", "Old")]);
        let input = "[[Old]] [[Plan]] [[a/Plan]]";
        let (output, edits) = rewrite_wikilinks(input, &before, &after, "a/Plan", "a/Plan");
        assert_eq!(output, input);
        assert!(edits.is_empty());

        let before = LinkIndex::new([("a/Plan", "Unique"), ("b/Plan", "Old")]);
        let (output, _) = rewrite_wikilinks("[[Unique]]", &before, &after, "a/Plan", "a/Plan");
        assert_eq!(output, "[[a/Plan]]");
    }

    #[test]
    fn suffix_cannot_redirect_a_link_to_an_unrelated_note() {
        let before = LinkIndex::new([("Old", "Old"), ("New.md", "Details")]);
        let after = LinkIndex::new([("New", "New"), ("New.md", "Details")]);
        let (output, _) = rewrite_wikilinks("[[Old.md]]", &before, &after, "Old", "New");
        assert_eq!(output, "[[New]]");
    }
}
