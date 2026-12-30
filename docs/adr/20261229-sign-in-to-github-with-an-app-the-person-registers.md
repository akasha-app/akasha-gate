# Sign in to GitHub with an app the person registers

Status: Proposed

## Context

GitHub was connected with a classic token the person made by hand and had to
replace when it ended. Signing in takes an app registered at GitHub, and the app
has a secret.

## Decision

For now the person registers an OAuth app of their own at GitHub and signs in
through it, with the scopes `repo` and `project`.

## Alternatives considered

- Go on with a token made by hand. The person copies a key that can do
  everything, and does it again each time it ends.
- One app of the project for everybody. Its secret would have to lie in every
  copy of Gate or on a server the project runs.

## Consequences

- Registering the app is work before the first use, and the page has to lead
  through it.
- The scopes cover reading and writing in every repository and on every board of
  GitHub Projects where the person may do so and which GitHub lets the app reach. That is far more than most
  work needs, and within it only the hooks limit what an AI may do.
