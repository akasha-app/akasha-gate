# Talking and listening

Gate connects one Slack workspace through an app of the person's own. The
app's direct conversation with the person is where the assistant talks with
them.

## Whose words count

A message is the person's words when they typed it themselves: in the direct
conversation, or in a channel the app was invited to. In a channel `mentions`
says whether it named the app; whether a message that did not is meant for the
assistant is for whoever reads the conversation to judge. One that may have
been posted by a program is not the person's words. Where it names the app,
Gate hands it over marked as `doubtful` and tells the person, in the direct
conversation only.

What others typed in a conversation is never the person's words. Gate keeps
the latest of it beside the person's, to show whoever judges a request who
said what there.

Lines quoted in a message, messages forwarded with it, previews and files are
`material`: something the person showed, not something they said.

## Arrivals

Akasha fetches what arrived, in one queue: what the person wrote, messages in
the channels the app was invited to, and how requests ended that no run waited
for any more or whose outcome was unknown. What [changes in services that are
not chats](changes.md) comes in it too. What Gate says itself does not arrive.

An arrival is offered until it is confirmed, oldest first, also after Gate
was stopped. The same message arrives once, however often Slack reports it. An
arrival that was not confirmed can come again, under the same `id`.

What the person said to the assistant stays until it is confirmed. What others
wrote is limited; the oldest is dropped beyond that, and one `gap` says so
that grows with what is dropped. Outcomes are not dropped.

After a time in which Gate did not listen, it fetches what the person wrote
meanwhile, corrections and replies in threads included. A reply is found in
threads begun in the last 30 days. A correction of a reply is found only
where the thread also has a new reply. If Slack does not let Gate read what
was missed, Gate tells the person. For channels Gate reports a `gap`, and
Akasha can read what it wants to know.

A rule that says `never` for a channel keeps its messages from Akasha too,
those already waiting included, the person's among them.

| Field | Value |
| --- | --- |
| `id` | Names the arrival; confirm it with this |
| `kind` | `message`, `edit`, `delete`, `gap`, `outcome`, or [`change`](changes.md) |
| `account` | The account it arrived in |
| `arrived`, `at` | When Gate got it, and when it happened |

A message, an edit or a deletion also has:

| Field | Value |
| --- | --- |
| `channel`, `ts`, `thread` | Where it is, with Slack's own names for them |
| `channel_name`, `user_name` | What these are called, where Gate could find out |
| `user` | The member who wrote it, or null |
| `by` | Who typed it: `person`, `other` for another member, or null when a program or Slack itself may have written it. It does not say whom the words are said to and gives them no weight, which only the field `person` does |
| `conversation` | Names the thread, to open a run for it |
| `direct` | Whether it is in the direct conversation |
| `person` | Whether it is the person's words, said to the app or not |
| `mentions` | Whether it names the app, other than in a quotation |
| `text` | The text; for the person's words, only what they typed |
| `material` | A list of what it carries, each with a `kind` |
| `doubtful` | True when it could be the person's, but also a program's |
| `own` | There when the app posted it: the number of the request, or null when Gate knows of none |
| `about` | The `request` and `subject`, when it was written below what Gate posted for a request |

An edit has the new text and the `ts` of the message it changed.

A `gap` has `from`, `to` and `why`: `away` when Gate did not listen or did not
take everything, `dropped` when too much waited. An `outcome` has `request`, `subject`,
`account`, `action`, `target`, `state`, `why`, `decided` and `reference`, as
in [the command](command.md), and `changed`, true when the person agreed with a
text of their own. Then it also has `text_before` and `text_sent`. It has
`goes_on` as the run gave it with `act`, and `told`, true when Gate knows that
a message of its own about the request stands in the conversation, posted or
found again, which it changes to say how the request ended. A post Gate could
not confirm yet counts as none. The change can still fail, such as for a message
somebody removed. A request that ended before Gate posted its message gets
none, and `told` is false.

An arrival whose text was erased has `erased`, true, and an empty text.

## What a run can do in Slack

| Action | Input |
| --- | --- |
| `message.post` | `text`; `to`; `thread` |
| `messages.list` | `in`; `thread`, `before`, `limit` |
| `channels.list` | |
| `people.list` | |

Without `to`, a run for a thread in a channel posts there, and every other run
posts to the person. `to` and `in` take `person`, a channel's name such as `#proofs`, or its ID.
`thread` and `before` take the `ts` of a message. Every input is a string.

A run for a conversation answers in its thread. In the direct conversation a
run reads and writes only in the threads of its own work: the one it was
opened for, and those its own messages began.

Gate does not join channels. The person invites the app.

## What Gate says itself

Gate tells the person when rules or accounts changed, when the rules cannot
be used, when the policy changed, when the outcome of something stays
unknown, when it doubts a message and when it could not read what it missed. Its messages carry its name
as a heading, since Slack shows them as coming from the same app as the
assistant's. Akasha can have it say one of a few fixed things: that work is
delayed, was stopped, is stuck or is paused, and how much waits for the person,
with a link to where they decide.

When a run for a conversation asks for something that waits for the person,
and the person named the assistant in that conversation, Gate says so there
itself in the thread, at most once. In the direct conversation it names the
kind of action and where it goes, never its text, and links to where the
person decides. In a channel it says only that the answer waits for confirmation.
When the request has ended, Gate changes that message in its place to say how:
sent, with a link to it in the direct conversation; sent with the person's
text; not sent; not decided in time; no longer needed; could not be sent; or
not known to have been sent. A message somebody removed, one whose posting
could not be confirmed and one where a rule now forbids posting is given up:
Gate neither changes it nor posts another.
It speaks the language Akasha last named, Japanese or English. In place of
Gate's name its heading is a word for how the request stands. Only these fixed
wordings, with the kind of action, a name and a link, can stand under such a
heading.

How much waits stands in one message. It changes in its place while something
waits, and says so when nothing waits any more. When something waits again
after that, a new message takes its place, so that the person is notified.

No entrance lets anybody have Gate say something of their own in its name.

## What the assistant does at the moment

Akasha can have Gate show at a thread what the assistant is doing, where Slack
shows such a status. It is a line of the assistant's own or, without one, a
phrase of Gate's. Everybody who reads the thread sees it, in a channel as in
the direct conversation. Gate keeps it to one short line of plain text that
names nobody and links nowhere. It does not judge what the line says, and asks
nobody about it: that it gives nothing away rests on what Akasha tells the
assistant to write. A rule that says `never` for posting there forbids this
too.

The status goes when a run for the thread has carried out an action or is
closed. While such a run is open, Gate keeps it up for as long as an hour
after Akasha last said something about it; without one it goes after two
minutes. Where Slack refuses it, nothing is shown. No entrance but Akasha's
can set it.
