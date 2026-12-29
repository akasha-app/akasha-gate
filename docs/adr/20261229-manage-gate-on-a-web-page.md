# Manage Gate on a web page

Status: Proposed. Amends
20261227-let-akasha-begin-a-connection-without-seeing-its-keys.md and
20261227-let-akasha-remove-and-replace-an-account-the-person-asks-it-to.md.

## Context

The person managed Gate with a command in the terminal, and a few things on
Akasha's page. Connecting a service leads through the browser anyway, and
somebody who uses Gate without Akasha has no page at all.

## Decision

The person manages Gate on a web page: they connect, replace and remove accounts,
let AIs in, say which tools each is shown and read the record. The page shows the
hooks but cannot change them. Run by itself, Gate brings that page along. A program
that runs Gate within itself shows all of it on its own page instead.

Whichever page it is, a key goes from the browser to Gate alone. That holds for one
the person types in as well.

Once the page covers what the management command does, the command goes. What stays
on the command line is starting Gate and starting over after a lost login.

## Alternatives considered

- Keep the command beside the page. Everything would have to be built twice, and
  a command that needs no passkey would be the way around it.
- Leave the page to Akasha. Gate could not be managed without it.
- Always use Gate's own page, and only link to it from Akasha's. The person would
  have two places and two logins to look after one assistant.
- Have the project host the page. The person would need its server to manage
  what lies on their own machine.

## Consequences

- Managing Gate takes a browser, and setting its hooks an editor and a restart.
- What the person automated with the command has to move or goes.
- What can be managed has to be looked after in two pages.
