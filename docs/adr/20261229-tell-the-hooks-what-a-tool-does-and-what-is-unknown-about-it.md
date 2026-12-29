# Tell the hooks what a tool does and what is unknown about it

Status: Proposed. Supersedes 20261220-classify-an-action-by-what-it-does.md.

## Context

Gate worked out what an action does and refused every action it had no code
for. That fits a few actions of its own. The tools of a service's own server are
many, and they change when the service changes them.

## Decision

The part of Gate that knows a service, its connector, says what each tool means:
whether it only reads, what its target is, what that lies in and how far it
reaches. Whatever it
does not know it calls unknown, a whole tool included, and the hooks are told
so. Gate neither refuses the unknown itself nor passes it off as harmless.

## Alternatives considered

- Refuse what there is no code for. The person could not have it even after
  looking at it, and every new tool would wait for a release of Gate.
- Treat the unknown as the strictest known kind. A hook could not tell what is
  known to be dangerous from what nobody has looked at.
- Let the AI say what its call does. It is the party the question is about.

## Consequences

- A hook has to have an answer for the unknown, and a careless one lets it out.
- Where a tool no longer looks as the connector knows it, what was known about it
  becomes unknown until the connector is brought up to date. A service that changes
  what a tool does and not how it looks goes unnoticed.
