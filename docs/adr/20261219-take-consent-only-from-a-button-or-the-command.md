# Take consent only from a button or the command

Status: Proposed

## Context

The person talks with their assistant in the same conversation where it asks
for consent. A "yes" there can answer another question, be quoted, or be
posted by a program.

## Decision

A request is approved by a button on the question itself, pressed by the
person, or with the command on the machine. No text approves anything. A yes
covers exactly what the question showed and is used once.

## Alternatives considered

- Read the answer from the conversation. Somebody has to interpret it, and
  what a program posted in the person's name would count.
- Keep a yes for similar requests. The person agreed to what they saw, and
  can write a rule when they mean more.

## Consequences

- When more people would see it than the question said, the person is asked
  again.
- What cannot be shown whole cannot be approved where it is shown.
