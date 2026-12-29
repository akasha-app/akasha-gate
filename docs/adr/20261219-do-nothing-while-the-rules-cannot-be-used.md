# Do nothing while the rules cannot be used

Status: Superseded by
20261229-leave-every-judgement-to-hooks.md.

## Context

The person writes rules in a file. They can mistype a name, and the channel
a rule names can be renamed.

## Decision

A rule that cannot be understood, or that names something nobody knows, makes
the whole file unusable. Until it is mended Gate neither acts nor reads for
anyone, and tells the person what is wrong. A name is looked up once, and
the rule then holds for the thing it meant, whatever that is called later.

## Alternatives considered

- Skip the broken rule. It may be the one that says never.
- Go on with the last rules that could be used. They may be looser than what
  the person just wrote, and the person believes the new ones hold.

## Consequences

- A typing error stops the assistant. The command refuses to write one.
