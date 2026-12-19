# Keep the keys in a process of their own

Status: Proposed

## Context

An assistant needs accounts to speak and act. It is also the part that reads
text from strangers and can be talked into things. Components of Akasha
share a data directory that the assistant can write to.

## Decision

One resident process holds the keys and every connection to a service. The
assistant reaches it only with requests. Its data, its rules among them,
lives apart from the directory the other components share.

## Alternatives considered

- Give the assistant the keys and tell it what it may do. An instruction
  holds until a better-worded one comes along.
- Use the tool servers the assistant's own program offers. Its settings then
  decide what is allowed, each program has others, and none of them keeps a
  record the assistant cannot change.
- A command without a resident process. It would run as the assistant and
  with what the assistant can read, and nobody would listen in between.

## Consequences

- Something has to keep the process running.
- Keeping the assistant from the process's files is left to its confinement.
  The process cannot do that for itself on one account.
