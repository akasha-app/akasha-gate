# Let an account go on without a permission it was not asked for

Status: Proposed

## Context

What Gate offers of a service grows, and with it what a sign-in asks for. The
accounts connected before have the permissions that were asked for then.

## Decision

An account that lacks a permission for a part of what Gate offers goes on working
for all else. Gate says which permission it lacks, apart from the troubles that
keep an account from working, and refuses what needs it with a code of its own.
The person gives it by signing in again to the same account.

## Alternatives considered

- Treat it as a trouble of the account. Whoever uses Gate leaves an account in
  trouble alone, and the person would lose what worked the day before.
- End the sign-in, so that the person has to sign in anew. An update would stop
  every account for something the person may never need.
- Leave it to the service to refuse. Its refusal does not tell the person what to
  do, and reads like one of the thing that was asked for.

## Consequences

- A connector has to know which permission each part needs, and what its account
  was given.
- What an account can do differs with the day it was connected.
