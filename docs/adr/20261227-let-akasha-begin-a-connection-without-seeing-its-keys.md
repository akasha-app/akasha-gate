# Let Akasha begin a connection without seeing its keys

Status: Proposed. Amended by
20261227-let-akasha-remove-and-replace-an-account-the-person-asks-it-to.md and
20261229-manage-gate-on-a-web-page.md.

## Context

Only the person's own command could connect an account. For Slack that meant
making an app, copying two tokens and finding one's member ID, which is far too
much work before the first message. The person wants to connect from Akasha's web
page. Slack can make the app for them and hand its keys over once they allow
it, given one token that lapses within a day.

## Decision

Akasha may connect an account in the person's name, but only by a setup that the
person allows at the service. Akasha passes on what lets Gate begin and the code
the browser comes back with. Gate alone trades them for the account's keys.
What a setup needs until then is never written down. Connecting with keys made
by hand, replacing keys and removing an account stay with the person's own
entrance.

This is sound because the page behind which Akasha asks is the person's own,
which they are logged in to, and because the keys never pass through Akasha.

## Alternatives considered

- Leave connecting to the command alone. The person would still move between a
  terminal and the browser, and the page could only explain how.
- Let Akasha connect with finished keys. They would pass through a program that
  also handles what strangers wrote, and could be kept there.
- One app for everybody, run by the project. Its secret would have to lie on a
  server of the project or in every copy of Gate.

## Consequences

- Whoever holds Akasha's entrance can add an account, though not without
  somebody allowing it at the service. It cannot replace or remove one.
- Akasha sees the short-lived token once, on its way to Gate.
- A setup does not outlive Gate. When Gate is stopped by force, what was made at
  the service for it stays there.
