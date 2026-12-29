# Take consent only from the Desk or the command

Status: Superseded by
20261229-leave-every-judgement-to-hooks.md.

## Context

The person talks with their assistant in Slack. A "yes" there can answer
another question, be quoted, or be posted by a program. Questions also come
from more places than Slack, and the person wants to find all of them in one.

## Decision

The person answers a request in the Desk, which is a part of Akasha, or with
the command on the machine. Nothing in a conversation approves anything. A
yes covers exactly the version of the request that was read and is used
once. Where the request is a text, the person can answer with one of their
own, and that is what is sent.

## Alternatives considered

- Read the answer from the conversation. Somebody has to interpret it, and
  what a program posted in the person's name would count.
- Buttons in Slack. The person would have a second place for the same
  questions, one that cannot show a long text or take a better one.
- Keep a yes for similar requests. The person agreed to what they saw, and
  can write a rule when they mean more.

## Consequences

- Akasha can answer in the person's name, so it has to be as trustworthy as
  the person's own command.
- In Slack Gate says only that something waits, and where.
- When more people would see it than the request said, the person is asked
  again.
