# Within a program's site

A program that runs Gate within itself makes Gate's paths a part of its own
site. It names the origin of that site when it starts Gate: an `https` one, or
an `http` one on `localhost`. A Gate that runs as a program of its own has no
such paths.

Gate checks for itself who comes. No page of another site gets in, and none
that reaches this computer by a name of its own. A program may name this
computer in `Host` as `localhost`, `127.0.0.1` or `[::1]`, with any port, or by
the origin's own name. It names the site as its `Origin`, or none.

## Calling

`/mcp` speaks the Model Context Protocol over HTTP, in its revisions `2026-07-28`
and `2025-11-25`, without a session. Whoever calls hands over the token of a
[run](calls.md#who-calls). With a token that is unknown, closed or older than
a day, nobody gets in.

An assistant finds one tool for everything each account can do, called by the
account and the tool: `studio__message_post`. Gate does not start, and connects no
account, where two would have the same name.

A tool that can change something also takes an object `gate`, which the service
does not get:

| Field | Value |
| --- | --- |
| `key` | Names the call, so that it is [made once](calls.md#the-same-call-again) |
| `reason` | Why it is made, for the hooks |
| `goes_on` | True where the work goes on with what comes of it |
| `until` | A time, until when it is wanted |

Gate's own tools work on the calls of the same work:

| Tool | Arguments | What it does |
| --- | --- | --- |
| `gate__accounts` | | Lists the accounts |
| `gate__call` | `call` | Shows how a call stands and what came of it |
| `gate__calls` | `state`, `key`, `limit` | Lists the calls, the newest first |
| `gate__withdraw` | `call` | Withdraws a call |

### What comes back

The structured content of an answer holds `result`, what the service gave, and
`gate`: the `call`, its [`state`](calls.md#how-a-call-ends) and the other fields a
call has [there](command.md#answers). The text says the same. An answer is an
error unless the call is `done` or `waiting`. What could not become a call has
the `error` with its [`code`](command.md#errors) instead.

An assistant is held for 50 seconds at most, or until a hook says that its
answer will take long. Then the call is `waiting` and goes on without it.

An assistant that hangs up or cancels before it was told anything takes its call
back, as far as it can still be [withdrawn](calls.md#how-a-call-ends) and nobody else
waits for it. When Gate stops, the call stays.

Too many calls at once, or one longer than 1 MiB, are refused.

## Connecting

The program asks Gate for a form, once the person agreed, and draws it on a page
of its own. It gets the names of the fields and the path to post them to. **The
keys go from the browser to Gate, and the program never gets one.** Only a page
of the site can post the form. It works once, within 15 minutes and until Gate
stops.

Gate answers by sending the browser on, never with what was typed:

- to the page the program named, with `connected`, the id of the account, or
  with `failed`, an [error code](command.md#errors). Where the service gave a word
  for its refusal, `why` holds it.
- to the service, where the person signs in there. The service sends the browser
  to the page the program named, with a `state` and either a `code` or an
  `error`. The program hands them to Gate, which then connects the account.

A form for new keys leaves the account the same, and refuses the keys of
another. What [the command](command.md#connecting) says of a setup, of replacing
and of removing holds here as well.
