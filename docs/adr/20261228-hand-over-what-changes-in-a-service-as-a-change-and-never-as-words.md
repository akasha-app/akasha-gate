# Hand over what changes in a service as a change and never as words

Status: Proposed

## Context

Arrivals had the shape of a chat: a channel, a thread, somebody who speaks and
perhaps speaks to the assistant. In a tracker or a set of notes things change
instead, and nobody there speaks to the assistant. Gate has no account of its
own there. It uses the person's, as other programs do, so that their name on a
comment does not show that they wrote it.

## Decision

What happens in such a service arrives as a kind of its own that names the item,
what happened to it and how it stands. None of it is ever the person's words,
whoever wrote it. What Gate did itself is told apart by the references of its
requests, not by the account that did it.

## Alternatives considered

- Hand it over as messages, with the item in the place of a channel. A reader
  would look for somebody to answer, and take a comment for something said to
  the assistant.
- Count what the person's account wrote as their words. Every program with a
  key of theirs could then give orders.
- Have the person make an account for the assistant in each service. Many
  services charge for one, and it sees nothing that is meant for the person.

## Consequences

- The person cannot give the assistant work by commenting in such a service.
- What Gate does there appears under the person's name to everybody else.
- While it is open whether an action arrived, news of the same account waits
  in Gate.
