# Events

Gate hands over what happens in the accounts it is connected to: what is said
in Slack, [what changes in other services](changes.md), and what Gate itself
has to tell.

## Receivers

Whoever wants to have events is named when Gate starts. Each receiver gets every
event and confirms it for itself. An event is offered, oldest first, until it is
confirmed, also after Gate was stopped. It comes once, however often the
service reports it; one that was not confirmed can come again, under the same
`id`. A receiver gets what arrives from the time it was first named, and Gate
keeps events for it from then on.

An event goes before the [hooks](hooks.md) first. While one waits for its hook,
only later ones of the same conversation or about the same item wait with it. A
receiver can ask whether it has everything up to a certain event, and what is
still held.

What the person said stays until it is confirmed. What others did is limited;
the oldest is dropped beyond that, and one gap says so that grows with what is
dropped. Outcomes are not dropped.

| Field | Value |
| --- | --- |
| `id` | Names the event; confirm it with this |
| `n` | Grows with every event |
| `kind` | `message`, `edit`, `delete`, [`change`](changes.md), `gap` or `outcome` |
| `arrived`, `at` | When Gate got it, and when it happened |
| `service`, `account` | The kind of the account, and its `id` and `name` |
| `provenance` | Where it comes from: `who`, `user`, `name`, `call` and `rewritten_by`, as [hooks](hooks.md#a-hook-that-is-a-program) see it. `call` is there when Gate did it for that call |
| `body` | What happened |

An event whose text was erased has `erased`, true, in its `body`, and empty
texts.

## Whose words count

`who` is `person` when the person typed the message themselves: in the direct
conversation with the app, or in a channel the app was invited to. One that may
have been posted by a program is not the person's words. Where it speaks to the
app and could be either, `who` is `unknown`.

A hook can write an event anew, and `who` stays what it was. Where
`rewritten_by` is not empty, an event of the `person` is not in their own words
any more.

`named` says whether a message speaks to the assistant. Whether one that does
not is still meant for it is for whoever reads the conversation to judge.

Lines quoted in a message, messages forwarded with it, previews and files are
`material`: something somebody showed, not something they said.

## What is said in Slack

A message, an edit or a deletion has in its `body`:

| Field | Value |
| --- | --- |
| `conversation` | Names the thread, to open a run for it |
| `channel`, `ts`, `thread` | Where it is, with Slack's own names for them |
| `channel_name` | What the channel is called, where Gate could find out |
| `direct` | Whether it is in the direct conversation |
| `mentions` | Whether it names the app, other than in a quotation |
| `named` | Whether it names the app or is in the direct conversation |
| `text` | The text; for the person's words, only what they typed |
| `material` | A list of what it carries, each with a `kind` |
| `about` | The `call` and `subject`, when it was written below what Gate posted for a call |

An edit has the new text and the `ts` of the message it changed.

After a time in which Gate did not listen, it fetches what was written in the
direct conversation meanwhile, corrections and replies in threads included. A
reply is found in threads begun in the last 30 days. A correction of a reply is
found only where the thread also has a new reply. For channels Gate reports a
gap, and whoever wants to know can read there.

## Gaps

Something can be missing between `from` and `to`. `why` is `away` when Gate did
not listen or did not take everything, `dropped` when too much waited, and
`unreadable` when the service did not let Gate read what it missed.

## Outcomes

The end of a [call](calls.md) arrives when nobody waited for it any more, or
when it is unknown. It has `call`, `subject`, `caller`, `tool`, `target`,
`state`, `withheld`, `hook`, `code` and `key`, and `goes_on` as whoever called
said it. `target` is null where it was not known. `reference` has the `id` and
`link` of what was made, unless a hook kept the result back. `changed` is true
when a hook wrote the text anew; then there are also `text_before` and
`text_sent`.

### New channels

A public channel that somebody makes arrives as a [change](changes.md) with `what`
`created` and an `item` of the kind `channel`. Its `name` begins with `#`, its `place` is
the workspace, and `by` tells who made it. It arrives also for a channel the app is not
in, and what is said there still does not.

One that was made while Gate was away arrives when it is back. An app made by hand before
Gate told of channels has to be subscribed to `channel_created` once; until then new
channels arrive only when the connection to Slack is opened anew.

## What can be done in Slack

| Tool | Arguments |
| --- | --- |
| `message.post` | `text`; `to`; `thread` |
| `message.update` | `message`, `text`; `in` |
| `message.remove` | `message`; `in` |
| `status.show` | `text`; `in`, `thread` |
| `messages.list` | `in`; `thread`, `before`, `limit` |
| `channels.list` | |
| `people.list` | |

Without `to`, a run for a thread in a channel posts there, and everybody else
posts to the person. The same holds for `in` where something is changed or
shown. `to` and `in` take `person`, a channel's name such as `#proofs`, or its
ID. `thread` and `before` take the `ts` of a message, and `message` takes that or
the whole `id` of the `reference` to one.

Only messages that the app posted itself can be changed or removed; any other is
refused before a hook is asked. A new text can be at most 4000 characters long.

`status.show` shows in a thread that something is under way, in at most 50
characters. Called without `text` it takes that away, and Slack does so by
itself after a while or once the app answers there. Nobody is notified. Where it
is `unknown` whether a status was shown, it stays so.

A run for a conversation answers in its thread. In the direct conversation a run
reads, writes, changes messages and shows a status only in the threads of its own
work: the one it was opened for, and those its own messages began.

Gate does not join channels. The person invites the app. Gate says nothing of
its own in Slack.
