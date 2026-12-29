# Let the person log in with a passkey

Status: Proposed. Amends
20261227-let-akasha-remove-and-replace-an-account-the-person-asks-it-to.md.

## Context

On the page for Gate the person connects services and lets AIs in. Other
programs and web pages on the machine reach the same address, and an AI may be able
to use the person's browser.

## Decision

The person logs in with a passkey. The first one is registered through a link
that works once. The passkey is asked for again, also of somebody logged in,
before an account is connected, replaced or removed, or an AI is let in.

A program that runs Gate within itself does this on its own page, and vouches to
Gate that it did.

## Alternatives considered

- A password. It can be typed into the wrong page, and a program that saw it
  once can use it from then on.
- A code from the terminal at each login. Whoever can read the terminal has it,
  and nothing would show that the person is there when it matters.
- No login, since only the machine can connect. That is every program on it.

## Consequences

- An open login alone can neither connect a service nor let another AI in.
- Losing the passkey needs a way back outside the page: a command on the machine.
  An unconfined program with the person's rights can run it too.
- Passkeys do not work at a bare IP address, so the page is opened at
  `localhost`.
- Gate cannot check what such a program vouches for.
