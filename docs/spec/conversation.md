# Talking and listening

Gate connects one Slack workspace through an app of the person's own. The
app's direct conversation with the person is where the assistant talks with
them.

## Whose words count

A message is the person's words when they typed it themselves in that
conversation. Messages in channels are not, whoever wrote them. A message in
the direct conversation that may have been posted by a program is not either;
Gate answers it with a note that nothing was started, and gives it to Senses
marked as doubtful.

Lines quoted in a message, messages forwarded with it, previews and files are
`material`: something the person showed, not something they said.

## Arrivals

Two programs fetch what arrived, each its own part.

- **Reflex** gets the person's words, and starts runs for them.
- **Senses** gets everything else: messages in the channels the app was
  invited to, and how requests ended that had to wait for the person or whose
  outcome was unknown.

An arrival is offered until it is confirmed, oldest first, also after Gate
was stopped. The same message arrives once, however often Slack reports it. A
reader can meet an arrival again that it did not confirm, under the same
`id`.

What the person said stays until Reflex has confirmed it. What waits for
Senses is limited; the oldest is dropped beyond that, and one `gap` says so
that grows with what is dropped.
Outcomes are not dropped.

After a time in which Gate did not listen, it fetches what the person wrote
meanwhile, corrections and replies in threads included. A reply is found in
threads begun in the last 30 days. A correction of a reply is found only
where the thread also has a new reply. If Slack does not let Gate read what
was missed, Gate tells the person. For channels Gate reports a `gap`, and
Senses can read what it wants to know.

A rule that says `never` for a channel keeps its messages from Senses too,
those already waiting included.

| Field | Value |
| --- | --- |
| `id` | Names the arrival; confirm it with this |
| `kind` | `message`, `edit`, `delete`, `gap` or `outcome` |
| `account` | The account it arrived in |
| `arrived`, `at` | When Gate got it, and when it happened |

A message, an edit or a deletion also has:

| Field | Value |
| --- | --- |
| `channel`, `ts`, `thread` | Where it is, with Slack's own names for them |
| `user` | The member who wrote it, or null |
| `material` | A list of what it carries, each with a `kind` |
| `words` | What the person said; only for Reflex |
| `conversation` | Names the thread to open a run for; only for Reflex |
| `about` | The `request` and `subject` when the person wrote below a question |
| `text` | The text; only for Senses |
| `doubtful` | True when it could be the person's, but also a program's |
| `own` | The `request` it came from when Gate posted it |

An edit has the new text and the `ts` of the message it changed.

A `gap` has `from`, `to` and `why`: `away` when Gate did not listen,
`dropped` when too much waited. An `outcome` has `request`, `subject`,
`account`, `action`, `target`, `state`, `why`, `decided` and `reference`, as
in [the command](command.md).

## What a run can do in Slack

| Action | Input |
| --- | --- |
| `message.post` | `text`; `to`, the person when left out; `thread` |
| `messages.list` | `in`; `thread`, `before`, `limit` |
| `channels.list` | |
| `people.list` | |

`to` and `in` take `person`, a channel's name such as `#proofs`, or its ID.
`thread` and `before` take the `ts` of a message. Every input is a string.

A run for a conversation answers in its thread. In the direct conversation a
run reads and writes only in the threads of its own work: the one it was
opened for, and those its own messages and questions began.

Gate does not join channels. The person invites the app.

## What Gate says itself

Gate tells the person when rules or accounts changed, when the rules cannot
be used, when the outcome of something stays unknown, when it doubts a
message and when it could not read what it missed. Its messages carry its name
as a heading, since Slack shows them as coming from the same app as the
assistant's. Reflex can have it say one of a few fixed things: that work is
delayed, was stopped, is stuck or is paused. No entrance lets anybody have
Gate say something of their own in its name.
