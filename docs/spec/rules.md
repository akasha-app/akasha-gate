# Rules and settings

The person writes both files in Gate's own directory,
`~/.local/share/akasha-gate` or the one `AKASHA_GATE_DIR` names. It must be
apart from the directory `AKASHA_DATA` names, and Gate does not start
otherwise.

## Rules

`rules.toml` holds consent and refusal given in advance. Gate reads it before
every action, so a change holds at once. The person is told of every change,
also of one made while Gate did not run.

```toml
[[rule]]
account = "studio"
action = "message.post"
to = ["#proofs"]
decision = "allow"
per_day = 5
until = 2027-03-31

[[rule]]
account = "studio"
action = "*"
to = ["#payroll"]
decision = "never"
```

| Field | Value |
| --- | --- |
| `account` | An account's name, or `*` |
| `action` | An action's name, or `*` |
| `to` | A list of targets. Left out or `["*"]`, every target |
| `decision` | `allow`, `ask` or `never` |
| `per_day` | How many in 24 hours; only with `allow`, and needed there |
| `until` | The last day the rule holds, without quotes |

When several rules match, the strictest holds: `never`, then `ask`, then
`allow`. A rule that allows names its account, action and targets, without
`*`. When its number is used up, the person is asked again.

Reading cannot wait for an answer, so `ask` refuses it as `never` does. Rules
that allow change nothing for it.

A channel can be named by its name or its ID. A name is looked up once: the
rule keeps meaning that channel when it is renamed. To have it looked up
anew, remove the rule, let Gate notice, and write it again.

A file with a mistake is not used in part. Gate then does nothing for the
assistant and tells the person what to mend. A field it does not know, or an
account, action or target nobody knows, is a mistake too.

`allow`, `ask`, `never` and `drop-rule` change the file from the command,
keep its comments, and refuse what would make it unusable.

## Settings

`settings.toml` is read when Gate starts. Every field can be left out; a
field it does not know keeps Gate from starting.

| Field | Default | Meaning |
| --- | --- | --- |
| `question_hours` | `24` | How long a question waits |
| `questions` | `10` | How many questions wait at once |
| `content_days` | `90` | How long the texts of requests are kept |
| `arrivals` | `10000` | How many arrivals wait for Senses |
