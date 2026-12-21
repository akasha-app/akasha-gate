# Count only what the person typed to the assistant as their words

Status: Superseded by
20261222-count-what-the-person-types-in-a-conversation-as-their-words-marked-whether-it-named-the-assistant.md.

## Context

What the person writes starts work with their authority, and the model
compares requests with it. Other programs can post in a person's name, and
messages carry quotations, forwarded messages and files somebody else wrote.
In channels the person talks with others too.

## Decision

Only what the person typed to the assistant is their word: in the direct
conversation, or in a channel where the message names the assistant. Whatever
shows a sign of a program is not, and the person is told. What a message
quotes or carries is handed over apart from the words, as material.

## Alternatives considered

- Count everything under the person's name. Any app they ever allowed to
  post for them could then give orders, and so could a remark to a colleague.
- Count the direct conversation only. The person could not ask for anything
  where the matter is being discussed.
- Drop what is doubtful. The person would wait for an answer that never
  comes.

## Consequences

- A message the person did type can be doubted, and they have to write it
  again or otherwise.
- Others in a channel can read what the person asks for there.
