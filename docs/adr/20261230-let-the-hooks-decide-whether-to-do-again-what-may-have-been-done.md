# Let the hooks decide whether to do again what may have been done

Status: Proposed. Amends
20261219-never-repeat-an-action-whose-outcome-is-unknown.md.

## Context

When Gate cannot learn how an action ended, an AI may ask for the same anew. That
took the person's yes, whatever the rules allowed. Gate no longer judges and has
no way to ask the person.

## Decision

An action asked for anew goes before the hooks like any other, and they are told
of the earlier one that may have been done. Where the person set no hook for it, it
passes. Gate itself still never acts a second time on its own.

## Alternatives considered

- Refuse it where there is no hook to ask. Gate would judge after all, and the
  person would have no way to have it done.
- Always ask the person. Only a hook knows whom to ask and where.

## Consequences

- A hook that does not look at the earlier one lets the same thing be done twice.
- Without a hook, an AI that asks anew can do the same thing twice.
