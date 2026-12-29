//! Whom a text of Slack notifies.

/// What Slack would turn into a notification: `<@U1>`, `<!here>`,
/// `<!subteam^S1|name>`.
pub(super) fn mentions(text: &str) -> Vec<(char, String)> {
    text.split('<')
        .skip(1)
        .filter_map(|part| part.split_once('>'))
        .filter_map(|(inside, _)| {
            let kind = inside
                .chars()
                .next()
                .filter(|first| "@!".contains(*first))?;
            let id = inside[1..].split('|').next()?;
            (!id.starts_with("date^")).then(|| (kind, id.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_mention_is_found() {
        let text = "<@U1> <@U2|mika> <!here> <!subteam^S1|printers> <https://a|@b> \
                    <!date^1^{date}|x> a < b > c";
        let found: Vec<String> = mentions(text).into_iter().map(|(_, id)| id).collect();
        assert_eq!(found, ["U1", "U2", "here", "subteam^S1"]);
    }
}
