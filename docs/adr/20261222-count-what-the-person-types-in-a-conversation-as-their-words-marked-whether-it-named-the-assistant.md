# Count what the person types in a conversation as their words, marked whether it named the assistant

Status: Proposed. Supersedes
20261220-count-only-what-the-person-typed-to-the-assistant-as-their-words.md.

## Context

People name the assistant once and go on without naming it, as they do with
each other. Only what named it counted as the person's words, so their own
follow-up in the same thread was nothing an answer could rest on, and the
answer to it waited for them. Whom a message is said to can only be read from
the conversation around it; who typed it Gate knows from the service.

## Decision

Whatever the person typed in a conversation the assistant takes part in is
their word, marked whether it named the assistant. What others typed there is
kept beside it and shown to whoever judges a request only as quoted material,
with who typed it; it never counts as the person's word. Whatever shows a sign
of a program is not the person's word either, and the person is told so only
where it named the assistant.

## Alternatives considered

- Count only what names the assistant. The person is asked about what they
  just asked for.
- Count what a model found to be said to the assistant. Gate would rest its
  consent on a judgment made by others, from text others wrote.
- Leave what others said out. Whoever judges an answer could not tell whom it
  answers, nor whether the person's unnamed words were meant for the
  assistant.

## Consequences

- What the person says to a colleague is their word too. Whoever judges has to
  tell from the conversation whether it was meant for the assistant, and the
  quoted text of others can try to persuade it.
- Gate keeps text that others wrote in channels, for as long as it keeps the
  person's, and it can be found and erased like theirs.
- Gate says that something waits only where the person named the assistant
  in the conversation.
