# Requests and consent

A run of the assistant asks Gate to do something in an account. Gate works
out what that does and decides. The run never learns a key and never reaches
the service itself.

## Who decides

- What only reads is done at once and recorded without the text that came
  back.
- What only the person sees and can be undone, such as an answer in their
  direct conversation, is done at once.
- What a [rule](rules.md) allows is done at once, what it forbids is refused,
  and what it wants the person asked about waits for the person.
- Everything else is put before a model, which Akasha asks. It lets the
  request pass, leaves it to the person, or refuses what is meant to harm
  without asking the person.
- What Gate has no code for is refused.

A verdict lifts no rule, no limit and no earlier refusal. When nobody gives
one within two minutes, the request waits for the person.

`act` waits up to a minute for the verdict and the sending, and then answers
with the state the request has. A request remains, and can be decided on,
when the run that asked has ended.

## What is shown

Whoever decides sees the whole text as it will be sent, where it goes, in
whose name it appears there, how many people and apps see it and how many of
them come from outside, or that anybody can, whom it notifies, and the assistant's reason, marked as the assistant's. What Gate
could not find out is null.

With it come the `words` the request rests on: what the person typed in the
conversation the run is for, with the time, as Gate received it and as it
reads now, each marked whether it named the assistant. A long conversation
comes with its latest words. A run for a task has the words that were passed
on to the task. Words said in the very thread the request replies in are
marked, as Gate knows it from the service and not from the run, so that an
answer where the person asked can be told from one sent elsewhere. Words
passed on to a task never are.

Beside them come the `others`: what others typed in that conversation, and what
the assistant posted there, each with who it was. They are quoted material and
never the person's words. Where the request replies in that thread, `asker`
says who typed there last, other than the assistant, as Gate knows it: the
person, another member, or a program that may have written it; its `by` is
null when Gate knows of nobody. Elsewhere `asker` is null.

A run can pass its words on, and only its own; what others wrote is never
among them. The run does not get to see any of this, nor why the model said
what it said.

When the person corrects or removes words a request rests on while it is
`judging`, the request gets a new version, so that a verdict about the old
words counts for nothing. Once it waits for the person it keeps its version,
since the person knows what they said.

## The person's answer

The person answers in Akasha's Desk or with the command. An answer counts
once, and only for the version that was read. Nothing written in a
conversation counts as an answer. It goes to the assistant like any other
message, with the request it was written under.

Where a request is `editable`, the person can agree with a text of their own.
It takes the place of the first one, and only it is sent.

After the decision Gate looks again. If more people would see it, or it goes
outside where it did not before, the person is asked anew and the decision is
void. If a rule now forbids it, it is not done. If a rule now wants the person
asked and only the model agreed, the person is asked.

A request that nobody answers expires, and nothing happens. Not more than
a few requests wait at once, and one piece of work can take no more than half
of the places. How often one piece of work can act and read within an hour is
limited as well.

When the person refused something, the same request for the same work is
refused without asking them again, until they lift that refusal.

## How a request ends

| State | Meaning |
| --- | --- |
| `judging` | Nobody has compared it with the person's words yet |
| `waiting` | It waits for the person |
| `approved` | It was agreed to, and Gate is about to look again and act |
| `sending` | It is under way |
| `done` | The service confirmed it, or Gate found it there |
| `failed` | The service refused it, or it certainly was not sent |
| `refused` | By the person or by a rule |
| `expired` | Nobody answered in time |
| `withdrawn` | A run of the same work took it back |
| `unknown` | It may or may not have been done |

When a request ends after the run stopped waiting for it, an `outcome`
[arrives](conversation.md). Where Gate said in the conversation that it waits,
it changes that message to say how it ended.

Gate never does the same request twice. When a connection breaks or Gate
stops while something is under way, Gate looks for it at the service. If it
does not find it, the request stays `unknown` and the person is told. A change
to something that was there, such as closing an issue, counts as done when it
stands as was asked for.

## Work and keys

A run is for one task or one conversation, and its requests belong to that
work. Later runs for the same work see them and can withdraw them. Runs for
other work do not.

Each request carries a `key` the run chooses. The same request under the same
key returns the first one. A different request under that key is refused. The
same request under another key returns the one that still waits or is under
way. If the earlier one ended as `unknown`, the person is asked even where a
rule allows it, and the request names the earlier one. What only the person
sees is not asked about: the earlier request is returned.

## The record and the texts

Every request, reading, verdict, answer, change of rules, account and run is
recorded with its time. The record can only grow and holds no text: not what
was sent, read or said, nor what the model thought of it.

The texts are kept apart from it. What was to be sent, and the words a request
rested on, are removed after the time the [settings](rules.md) give. The
reasons of the assistant and the model stay with the request.

`erase` removes a text at once. With `find` it names every request, arrival
and message said in a conversation that is still kept and holds the text, without
repeating it. With the ids it gave, it removes their texts for good, the
reasons included, and leaves the bare record. A request that is under way
keeps its text until it ended.
