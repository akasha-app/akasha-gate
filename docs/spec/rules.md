# Rules and settings

The person writes these files in Gate's folder, `gate/` in the directory
`AKASHA_DIR` names, `~/.local/share/akasha` when unset.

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
`*`. When its number is used up, a request is decided on as if the rule were
not there.

A rule that says `ask` or `never` for something holds for what lies within it
too, such as every repository of an owner. Where Gate cannot find out what a target
lies in, every such rule for the account that names targets holds for it. A
rule that allows holds for exactly the targets it names.

Reading cannot wait for an answer, so `ask` refuses it as `never` does. Rules
that allow change nothing for it. Reading that spans several targets, such as
a search, leaves out without a word what a rule keeps back.

A channel can be named by its name or its ID. A name is looked up once: the
rule keeps meaning that channel when it is renamed. To have it looked up
anew, remove the rule, let Gate notice, and write it again.

Rules belong to an account's name and stay when the account is removed or
replaced. For the account that is connected under the name next, every channel
name is looked up anew. In another workspace a rule then means the channel that
has the name there, one that allows included.

A file with a mistake is not used in part. Gate then does nothing for the
assistant and tells the person what to mend. Of what arrives it then hands
over only what needs no rule, such as the person's words in their direct
conversation. A field it does not know, or an account, action or target nobody
knows, is a mistake too.

A rule that names an account that [rests](command.md#accounts-that-rest) stays
as it is and is no mistake, as long as Gate looked its names up while the account
worked. A name it did not is a mistake, because nobody can look it up now. The
rule holds again with the account.

`allow`, `ask`, `never` and `drop-rule` change the file, from the command or
from Akasha, keep its comments, and refuse what would make it unusable.

## The policy

`policy.md` holds what the person wants the model to go by when it compares a
request with their words, in sentences of their own. Gate does not read
anything into it. It hands the text to whoever asks the model, and tells the
person when the file changed. The policy lifts no rule.

## Settings

`config.toml` is read when Gate starts. Every field can be left out; a
field it does not know keeps Gate from starting.

| Field | Default | Meaning |
| --- | --- | --- |
| `question_hours` | `24` | How long a request waits for a decision |
| `questions` | `10` | How many requests wait for a decision at once |
| `content_days` | `90` | How long the texts of requests and the person's words are kept. An arrival keeps its text until it is confirmed |
| `arrivals` | `10000` | How many arrivals from others wait for Akasha |
