# Requests and consent

A run of the assistant asks Gate to do something in an account. Gate works
out what that does and decides. The run never learns a key and never reaches
the service itself.

## What is done at once, and what is asked

- What only reads is done at once and recorded without the text that came
  back.
- What only the person sees and can be undone, such as an answer in their
  direct conversation, is done at once.
- Everything else waits for the person, unless one of their
  [rules](rules.md) allows it.
- What Gate has no code for is refused.

A rule can forbid any of these, or have the person asked about what would
otherwise be done at once.

## The question

The person is asked in their direct conversation, in the thread the work
belongs to. The question shows the whole text as it will be sent, where it
goes, how many people and apps see it and how many of them come from outside,
whom it notifies, and the assistant's reason, marked as the assistant's. What
Gate could not find out, it says.

The person answers with a button there or with the command. An answer counts
once, and only for what the question showed. Words do not count as an answer.
They go to the assistant like any other message, with the request they were
written under.

A text too long to show is approved with the command.

After a yes Gate looks again. If more people would see it, or it goes
outside where it did not before, the person is asked anew and the first
answer is void. If a rule now forbids it, it is not done.

A question that nobody answers expires, and nothing happens. Not more than
a few questions wait at once, and one piece of work can take no more than half
of the places. How often one piece of work can act and read within an hour is
limited as well. A question remains, and can be answered, when
the run that asked has ended.

When the person refused something, the same request for the same work is
refused without asking them again, until they lift that refusal.

## How a request ends

| State | Meaning |
| --- | --- |
| `waiting` | The person was asked |
| `approved` | They agreed, and Gate is about to look again and act |
| `sending` | It is under way |
| `done` | The service confirmed it, or Gate found it there |
| `failed` | The service refused it, or it certainly was not sent |
| `refused` | By the person or by a rule |
| `expired` | Nobody answered in time |
| `withdrawn` | A run of the same work took it back |
| `unknown` | It may or may not have been done |

Gate never does the same request twice. When a connection breaks or Gate
stops while something is under way, Gate looks for it at the service. If it
does not find it, the request stays `unknown` and the person is told.

## Work and keys

A run is for one task or one conversation, and its requests belong to that
work. Later runs for the same work see them and can withdraw them. Runs for
other work do not.

Each request carries a `key` the run chooses. The same request under the same
key returns the first one. A different request under that key is refused. The
same request under another key returns the one that still waits or is under
way. If the earlier one ended as `unknown`, the person is asked even where a
rule allows it, and the question says that it may be there already. What only
the person sees is not asked about: the earlier request is returned.

## The record

Every request, reading, answer, change of rules, account and run is recorded
with its time. The record can only grow. The texts that were to be
sent are kept apart from it and are removed after the time the
[settings](rules.md) give; the reasons stay.
