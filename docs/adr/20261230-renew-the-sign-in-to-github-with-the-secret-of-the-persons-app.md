# Renew the sign-in to GitHub with the secret of the person's app

Status: Proposed

## Context

A person signs in to GitHub through an app of their own
(20261229-sign-in-to-github-with-an-app-the-person-registers.md). An app
registered from January 5, 2027 on is only given tokens that end after eight
hours. GitHub renews one for whoever has the token made for that together with
the id and the secret of the app.

## Decision

Where the tokens of the app end, Gate renews them by itself. For that it keeps the
id and the secret of the app in its vault, with the tokens.

## Alternatives considered

- Keep neither, and refuse an app whose tokens end. Whoever registers an app from
  then on could connect only with a token made by hand, which the person has to
  copy and to replace.
- Keep neither, and let the person sign in again every eight hours. Nothing would
  arrive in between, and an assistant works while the person is away.

## Consequences

- Whoever can open the vault can also act as the app. The app is the person's own,
  and the token beside its secret already opens everything the app may do.
- GitHub ends the old tokens as it gives new ones. When Gate ends before it has kept
  these, the person has to sign in again.
- For an app whose tokens do not end, nothing more is kept than before.
