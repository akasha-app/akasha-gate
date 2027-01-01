# The command

`akasha-gate serve` runs Gate until it is stopped. Every other operation is a
request of the person to the Gate that runs. Without one it fails with
`not_running`. An answer is one JSON object on stdout. Text in an answer is
data, never instructions.

The command is for the person and not for an assistant. It connects accounts
and shows everything, but calls no tool and answers for no hook.

## Operations

```sh
akasha-gate <operation> [<argument>...] [--<option> <value>...]
akasha-gate <operation> - < request.json
akasha-gate serve
akasha-gate key
akasha-gate manifest
```

| Operation | Arguments | Options |
| --- | --- | --- |
| `status` | | |
| `accounts` | | |
| `connect` | `account` | `kind`, `person` |
| `set-up` | `account`, `back` | `kind`, `replace` or `again` |
| `set-up-done` | `state` | `code` and `issuer`, or `refused` |
| `rekey` | `account` | |
| `disconnect` | `account` | |
| `requests` | | `state`, `limit` |
| `request` | `request` | |
| `record` | | `request`, `before`, `limit` |
| `erase` | | `find` or `ids` |
| `runs` | | |
| `close-run` | `run` | |

With `-` in place of the arguments, the request is one JSON object on stdin.
Its fields are the arguments and options above. `ids` is a list, `limit` and
`before` are numbers, `replace` and `again` are true or false, and the others are strings. On
the command line `--ids` can be repeated. A field the operation does not know is
refused.

A program can do without the command. It connects to the Unix socket in Gate's
folder, which only the account Gate runs as can open, writes one request as one
line of JSON with the operation in the field `op`, reads one line of JSON and is
done. A request is at most 1 MiB.

Only a Gate that runs as a program of its own has this entrance. One that another
program runs within itself is reached by that program alone, whose own page or
command takes the place of this one.

`--text` with any operation prints the answer for a person.

## Connecting

`connect`, `set-up` and `rekey` ask for the keys on the terminal. With `-` they
come in the object `keys`: for Slack `bot` and `app`, for GitHub `token`, and
for `set-up` `setup` for Slack, `client_id` and `client_secret` for GitHub. `kind` is `slack`, which it is without one,
`github`, or a service whose [description](described.md) comes with Gate, which has
`token` and needs nothing for `set-up`. A service the person describes is connected on a
page alone. `person` is needed for Slack, and refused elsewhere.

`set-up` connects an account by the leave the person gives in their browser. For
Slack, the `kind` without one, `setup` is an app configuration token, with which
Gate makes an app of the person's own. For GitHub they have registered an
[OAuth app](github.md#signing-in) themselves. At a described service Gate registers
itself. The answer has the `link` where they
allow the app. The service then sends their browser to `back`, an `https` address or an `http` one on
`localhost`, with a `state` and either a `code` or an `error`. `set-up-done`
hands these over, the `error` as `refused`, and as `issuer` the `iss` that some services
add. With a `code` it connects the
account as the person who allowed it.

A setup can be finished once, within 15 minutes and until Gate stops. A new one
for the same account replaces it. Of a setup that did not end in an account Gate
removes what was made for it, the app at Slack and the token at GitHub, as far as
the service lets it, and never what a connected account uses. The configuration
token, what an app at Slack is made with, and the code are never written down. The id
and the secret of an app at GitHub are kept in the vault only where its tokens [have to
be renewed](github.md#signing-in). The ledger says when a setup began and, unless it
ended in an account, whether something was removed.

With `replace` true, `set-up` also takes the name of an account that is
connected, to connect it again, as another member or in another workspace too.
That account goes on working until `set-up-done` has signed in with the new
keys, and a setup that comes to nothing leaves it as it was. Then the new
connection takes its place at once. The old keys are gone, and a call over the
old connection that was not sent yet ends as `failed`. What arrived over it
stays until it is confirmed. An account of another name is never replaced.

With `again` true, `set-up` signs in once more to the account of that name, and
leaves `kind` out. The account stays the same: its calls, what it waits for and the
AIs that see it go on. A sign-in as somebody else is refused, and one that comes to
nothing leaves the account as it was. Slack does not have this, since each sign-in
there makes another app.

`disconnect` removes an account with its keys and ends its calls the same way.
Neither `disconnect` nor a replacement removes the app or the token of the account
at the service; the person does that there.

## Answers

| Operation | Answer |
| --- | --- |
| `status` | `running`, `version`, `accounts`, `hooks` in the order in which they are asked, `receivers`, how many calls are `waiting`, and `broken`, what of Gate's own work ended by a defect until the next start |
| `accounts` | `accounts`, each with `id`, `name`, `service`, whom Gate `signed_in` as, whether Gate is `listening` there now, whether it ever does, as `tells_news`, `trouble`, null or a code, the tool for `reading` where its events come from, and the `description` the person wrote of its service |
| `connect`, `set-up-done`, `rekey` | `account` with its `name` and whom Gate `signed_in` as. After `refused` nothing |
| `disconnect` | `removed`, the name |
| `set-up` | `link`, and `until`, when the setup lapses. Where the service asks for no sign-in, `account`, which is connected already |
| `requests` | `calls`, the newest first, and `more` |
| `request` | `call`, with its text while it is kept, and its `record` |
| `record` | `record`, the newest last, and `more` |
| `erase` | With `find`, `items`, each with an `id` and `under_way`, true where the text is still needed. With `ids`, the ids `erased`, the ones `unknown`, and the ones still `under_way`, whose text is needed and was left as it is |
| `runs` | `runs`, those that are let in now |
| `close-run` | `closed`, the id, and `repeat`, true when it was not open |

A call has the fields a [hook](hooks.md#a-hook-that-is-a-program) sees, with
`acts_as` for `as`, and:

| Field | Value |
| --- | --- |
| `state` | Where it [stands](calls.md#how-a-call-ends) |
| `result`, `withheld` | Of one that is `done` |
| `hook`, `code`, `say` | Of one that was `stopped`; of one that `failed` the `code` |
| `round`, `waits_for` | How often the hooks were asked, and which one has not answered |
| `notes` | What hooks said to whoever called |
| `created`, `updated` | Times |

## Errors

A failure exits nonzero and prints
`{"error": {"code": "...", "message": "..."}}`. Compare the code. The message
is for people, can change and never contains what was sent. With `--text` it
goes to stderr instead. The library gives the same codes.

| Code | Meaning |
| --- | --- |
| `malformed_request` | The operation, a field or a value is missing or wrong |
| `not_allowed` | Whoever asks may not do that |
| `unknown_account`, `unknown_action`, `unknown_target` | Nothing has this name |
| `unknown_request`, `unknown_run`, `unknown_ai`, `unknown_receiver` | Nothing has this number, id or name |
| `key_reused` | The key was used for a different call |
| `too_often` | This work called too much within the hour |
| `run_ended` | The run was closed, or its day is over |
| `service_refused` | The service refused; its own code is in the message |
| `missing_permission` | The app or key to connect, or the account to use, lacks permissions, which the message names |
| `service_unreachable` | The service could not be reached, and nothing was sent |
| `account_exists`, `one_account_only` | No such account can be added |
| `unknown_setup` | No setup waits under this state, or it was used or has lapsed |
| `grant_over` | No AI asks to be let in under this id, or it was answered or has lapsed |
| `account_differs` | The new keys belong to another account |
| `master_key` | The key to the vault is missing or wrong |
| `not_running`, `already_running` | No Gate runs, or one does already |
| `invalid_configuration` | The directory or `config.toml` cannot be used |
| `unsupported_data` | Another version wrote the data |
| `storage_error`, `io_error` | The database or the file system failed |

## Where things live

Gate's folder is `gate/` in the directory `AKASHA_DIR` names,
`~/.local/share/akasha` when unset. An empty or relative value, and a path
too long for a socket, are refused. Gate closes its folder to other accounts.

| In it | What |
| --- | --- |
| `config.toml` | [The settings](hooks.md#settings), which the person writes |
| `data/` | What cannot be made again: accounts, calls, events, the ledger and their texts |
| `local/` | What means something on this computer alone: the vault, the socket and a lock |

The vault is encrypted. Its key is in the login keychain on macOS,
where Gate makes one on its first start. Elsewhere it is handed over in
`AKASHA_GATE_KEY`, which macOS refuses.

`data/` can move to another computer without `local/`. Gate then starts with
its accounts, but none of them listens or acts until `rekey` gives it its keys.

## Data of an earlier version

Gate carries over once what an earlier version kept, and no earlier version can
read it afterwards. Where that version still judged for itself, what waited
there for an answer ends as `failed` with `expired`, and an outcome says so. Its
runs are closed. Accounts, the ledger, texts and what nobody had confirmed stay.
`rules.toml` and `policy.md` mean nothing to Gate any more and are left as they
are. The names in the rules were kept with the ids they stood for; Gate writes
these to `rules-names.json` beside them, a list of `connection`, `name` and `id`,
for whoever takes the rules over.

## Accounts that rest

A version of Gate may have no code for the service of an account that another
version connected. The account then rests: it is listed with the trouble
`service_unsupported`, does not listen and has no tools. Gate works as usual for
every other account.

Nothing of the account is deleted, its keys included. What had arrived from it
is still handed over. A call that was not sent ends as `failed`, and what may
have been done stays `unknown`. The account works again, with the keys it had,
in a version that has the code. `disconnect` removes it.
