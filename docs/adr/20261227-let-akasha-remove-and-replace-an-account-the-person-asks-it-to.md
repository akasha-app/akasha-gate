# Let Akasha remove and replace an account the person asks it to

Status: Proposed. Amends
20261227-let-akasha-begin-a-connection-without-seeing-its-keys.md.
Amended by 20261229-manage-gate-on-a-web-page.md and
20261229-let-the-person-log-in-with-a-passkey.md.

## Context

Akasha can connect an account from the person's page, but removing or replacing
one was left to the person's own command. Whoever connected in the browser had
to open a terminal to undo it, or to move to another workspace.

## Decision

Akasha may remove an account, and may replace one by a setup that the person
allows at the service. The old connection goes only once the new one stands.
Connecting with keys made by hand and handing over new keys for an account stay
with the person's own entrance.

This is sound for the reason that let Akasha connect: the page behind which it
asks is the person's own, which they are logged in to, a run of the assistant
cannot reach Akasha's entrance, and the keys never pass through Akasha.
Removing only takes access away, so Gate asks for no second confirmation.

## Alternatives considered

- Leave both to the command. The page could connect an account and not undo it.
- Remove first, then connect as before. A setup that comes to nothing would
  leave the person without the account they had.
- Have Gate ask the person in the service's conversation before it removes. An
  account is often removed because that conversation no longer works.
- Take the rules of an account away when it is replaced. What the person
  forbade would then be allowed to be asked for again without their knowing.

## Consequences

- Whoever holds Akasha's entrance can cut the assistant off from a service. They
  cannot put another account in its place without somebody allowing it there.
- Rules that allow something hold for whatever is connected under the account's
  name next.
- What Gate made at the service for the old connection stays there until the
  person removes it, since Gate keeps no key that could.
