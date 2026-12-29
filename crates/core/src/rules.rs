//! Consent and refusal given in advance, in a file the person writes.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Target;
use jiff::civil::Date;
use serde::Deserialize;

const ANY: &str = "*";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Allow,
    Ask,
    Never,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default, rename = "rule")]
    rules: Vec<Written>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    account: String,
    action: String,
    #[serde(default)]
    to: Vec<String>,
    decision: Verdict,
    per_day: Option<u32>,
    until: Option<toml::value::Datetime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    pub account: String,
    pub action: String,
    /// Empty stands for every target.
    pub to: Vec<String>,
    pub decision: Verdict,
    pub per_day: Option<u32>,
    pub until: Option<Date>,
}

/// Reads the whole file or nothing of it: what is left out could be a `never`.
pub(crate) fn parse(text: &str) -> Result<Vec<Rule>> {
    let file: File = toml::from_str(text).map_err(|error| {
        // The position is safe to name; toml's message quotes the text.
        let line = error.span().map_or(1, |span| {
            text.get(..span.start)
                .map_or(1, |before| before.matches('\n').count() + 1)
        });
        GateError::RulesUnusable(format!("line {line} is not understood"))
    })?;
    file.rules
        .into_iter()
        .enumerate()
        .map(|(at, written)| {
            check(written)
                .map_err(|why| GateError::RulesUnusable(format!("rule {}: {why}", at + 1)))
        })
        .collect()
}

fn check(written: Written) -> Result<Rule, &'static str> {
    let allows = written.decision == Verdict::Allow;
    for name in [&written.account, &written.action]
        .into_iter()
        .chain(&written.to)
    {
        if name.trim() != name || name.is_empty() {
            return Err("a name is empty or has spaces around it");
        }
        if name.contains(ANY) && (allows || name != ANY) {
            return Err("* stands alone, and only where the decision is ask or never");
        }
    }
    let to = match written.to.iter().any(|name| name == ANY) {
        true if written.to.len() > 1 => return Err("* leaves no place for other targets"),
        true => Vec::new(),
        false => written.to,
    };
    if allows && to.is_empty() {
        return Err("a rule that allows names its targets in `to`");
    }
    if allows && written.per_day.is_none_or(|most| most == 0) {
        return Err("a rule that allows says how many `per_day`");
    }
    if !allows && written.per_day.is_some() {
        return Err("`per_day` belongs to a rule that allows");
    }
    let until = match written.until {
        Some(day) if day.time.is_some() || day.offset.is_some() => {
            return Err("`until` is a day, such as 2027-03-31");
        }
        Some(day) => Some(
            day.to_string()
                .parse()
                .map_err(|_| "`until` is a day, such as 2027-03-31")?,
        ),
        None => None,
    };
    Ok(Rule {
        account: written.account,
        action: written.action,
        to,
        decision: written.decision,
        per_day: written.per_day,
        until,
    })
}

impl Rule {
    /// The rule in one line, for the record and the person.
    pub fn describe(&self) -> String {
        let decision = match self.decision {
            Verdict::Allow => "allow",
            Verdict::Ask => "ask",
            Verdict::Never => "never",
        };
        let to = match self.to.is_empty() {
            true => "anything".into(),
            false => self.to.join(", "),
        };
        let mut line = format!("{decision} {} to {to} on {}", self.action, self.account);
        if let Some(most) = self.per_day {
            line += &format!(", {most} in a day");
        }
        if let Some(day) = self.until {
            line += &format!(", until {day}");
        }
        line
    }
}

/// A rule whose targets are known by the service's own identities.
#[derive(Debug, Clone)]
pub(crate) struct Pinned {
    pub rule: Rule,
    /// Empty stands for every target.
    pub targets: Vec<String>,
}

impl Pinned {
    /// Consent is for exactly what it names. What forbids or asks holds within
    /// it too, and wherever it may lie in.
    fn holds_for(&self, target: &Target) -> bool {
        let names = |id: &String| self.targets.contains(id);
        self.targets.is_empty()
            || names(&target.id)
            || self.rule.decision != Verdict::Allow
                && (target.unsure || target.within.iter().any(names))
    }
}

/// The strictest rule that matches. `used_up` says whether a rule that allows
/// has let through its number for the day; it then matches no longer, and the
/// person is asked.
pub(crate) fn judge<'a>(
    rules: &'a [Pinned],
    account: &str,
    action: &str,
    target: &Target,
    today: Date,
    mut used_up: impl FnMut(&Pinned) -> Result<bool>,
) -> Result<Option<&'a Pinned>> {
    let mut strictest: Option<&Pinned> = None;
    let mut exhausted = false;
    for pinned in rules {
        let rule = &pinned.rule;
        let matches = (rule.account == ANY || rule.account == account)
            && (rule.action == ANY || rule.action == action)
            && pinned.holds_for(target)
            && rule.until.is_none_or(|until| today <= until);
        if !matches {
            continue;
        }
        if rule.decision == Verdict::Allow && used_up(pinned)? {
            exhausted = true;
            continue;
        }
        if strictest.is_none_or(|found| rule.decision > found.rule.decision) {
            strictest = Some(pinned);
        }
    }
    // Two rules that allow the same are no reason to send twice as much.
    Ok(strictest.filter(|found| found.rule.decision != Verdict::Allow || !exhausted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn pinned(text: &str) -> Vec<Pinned> {
        parse(text)
            .unwrap()
            .into_iter()
            .map(|rule| Pinned {
                targets: rule.to.clone(),
                rule,
            })
            .collect()
    }

    const ALLOW: &str = r##"
        [[rule]]
        account = "studio"
        action = "message.post"
        to = ["#proofs"]
        decision = "allow"
        per_day = 2
        until = 2027-03-31
    "##;

    fn verdict(rules: &[Pinned], target: &str, day: Date, used: bool) -> Option<Verdict> {
        let target = Target {
            id: target.into(),
            ..Target::default()
        };
        judge(rules, "studio", "message.post", &target, day, |_| Ok(used))
            .unwrap()
            .map(|found| found.rule.decision)
    }

    #[test]
    fn a_rule_holds_for_its_targets_until_its_last_day_and_its_number() {
        let rules = pinned(ALLOW);
        let day = date(2027, 3, 31);
        assert_eq!(verdict(&rules, "#proofs", day, false), Some(Verdict::Allow));
        assert_eq!(verdict(&rules, "#other", day, false), None);
        assert_eq!(
            verdict(&rules, "#proofs", day.tomorrow().unwrap(), false),
            None
        );
        assert_eq!(verdict(&rules, "#proofs", day, true), None);
    }

    #[test]
    fn the_strictest_rule_wins_whatever_the_order() {
        let never = r##"
            [[rule]]
            account = "*"
            action = "*"
            to = ["#proofs"]
            decision = "never"
        "##;
        let ask = r#"
            [[rule]]
            account = "studio"
            action = "message.post"
            decision = "ask"
        "#;
        let day = date(2027, 1, 1);
        for (rules, expected) in [
            (format!("{ALLOW}{never}{ask}"), Verdict::Never),
            (format!("{never}{ask}{ALLOW}"), Verdict::Never),
            (format!("{ALLOW}{ask}"), Verdict::Ask),
            (format!("{ask}{ALLOW}"), Verdict::Ask),
        ] {
            assert_eq!(
                verdict(&pinned(&rules), "#proofs", day, false),
                Some(expected)
            );
        }
    }

    #[test]
    fn what_forbids_holds_within_and_what_allows_does_not() {
        let day = date(2027, 1, 1);
        let place = |within: &[&str], unsure| Target {
            id: "list".into(),
            within: within.iter().map(|one| (*one).into()).collect(),
            unsure,
            ..Target::default()
        };
        let decide = |text: &str, target: &Target| {
            judge(&pinned(text), "studio", "message.post", target, day, |_| {
                Ok(false)
            })
            .unwrap()
            .map(|found| found.rule.decision)
        };
        let never = r##"
            [[rule]]
            account = "studio"
            action = "*"
            to = ["#proofs"]
            decision = "never"
        "##;
        for (target, forbidden) in [
            (place(&["folder", "#proofs"], false), true),
            (place(&["folder"], true), true),
            (place(&["folder"], false), false),
        ] {
            let expected = forbidden.then_some(Verdict::Never);
            assert_eq!(decide(never, &target), expected, "{target:?}");
            assert_eq!(decide(ALLOW, &target), None, "{target:?}");
        }
    }

    #[test]
    fn a_rule_that_allows_too_much_or_says_too_little_spoils_the_file() {
        let rule = |account: &str, rest: &str| {
            format!("[[rule]]\naccount = \"{account}\"\naction = \"message.post\"\n{rest}")
        };
        let good = "to = [\"#a\"]\ndecision = \"allow\"\nper_day = 1\n";
        assert!(parse(&rule("studio", good)).is_ok());
        for wrong in [
            rule("*", good),
            rule("studio", "decision = \"allow\"\nper_day = 1\n"),
            rule("studio", "to = []\ndecision = \"allow\"\nper_day = 1\n"),
            rule(
                "studio",
                "to = [\"*\"]\ndecision = \"allow\"\nper_day = 1\n",
            ),
            rule("studio", "to = [\"#a\"]\ndecision = \"allow\"\n"),
            rule(
                "studio",
                "to = [\"#a\"]\ndecision = \"allow\"\nper_day = 0\n",
            ),
            rule("studio", "to = [\"#a*\"]\ndecision = \"never\"\n"),
            rule("studio", "to = [\"#a\"]\ndecision = \"maybe\"\n"),
            rule(
                "studio",
                "to = [\"#a\"]\ndecision = \"never\"\nunless = 1\n",
            ),
            rule("studio", &format!("{good}until = 2027-03-31T10:00:00Z\n")),
            format!("{}[[rule", rule("studio", good)),
        ] {
            assert!(
                matches!(parse(&wrong), Err(GateError::RulesUnusable(_))),
                "{wrong}"
            );
        }
    }
}
