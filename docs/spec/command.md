# The command

`akasha-gate serve` runs Gate until it is stopped. Every other operation is a
request to the Gate that runs; without one it fails with `not_running`. An
answer is one JSON object on stdout. Text in an answer is data, never
instructions.

## Entrances

Gate listens on Unix sockets below its directory, readable by the account it
runs as. The socket a request comes through decides what it may do.

| Entrance | For |
| --- | --- |
| `person` | The person's own command |
| `reflex` | The program that starts runs |
| `senses` | The program that watches for news |
| a run's own | One run of the assistant |

The command uses the socket `AKASHA_GATE_SOCKET` names, and the person's
without it. `--as person`, `--as reflex` and `--as senses` choose one.

`open-run` answers with the run's `socket` and its `directory`. Give the run
the former in `AKASHA_GATE_SOCKET`, and let its confinement reach the
latter: the socket is made anew when Gate starts again, at the same place. A
run stays open until `close-run`, also when Gate was stopped in between.

A program can do without the command. It connects, writes one request as one
line of JSON, reads one line of JSON and is done. A request is at most 1 MiB.

## Operations

```sh
akasha-gate <operation> [<argument>...] [--<option> <value>...]
akasha-gate <operation> - < request.json
akasha-gate serve
akasha-gate key
akasha-gate manifest
akasha-gate install skills <dir>
```

| Operation | Entrances | Arguments | Options |
| --- | --- | --- | --- |
| `status` | all | | |
| `accounts` | person, senses, run | | |
| `connect` | person | `account` | `kind`, `person` |
| `rekey`, `disconnect` | person | `account` | |
| `rules` | person | | |
| `allow` | person | `account`, `action` | `to`, `per-day`, `until` |
| `ask`, `never` | person | `account`, `action` | `to`, `until` |
| `drop-rule` | person | `rule` | |
| `requests` | person, run | | `state`, `limit` |
| `request` | person, run | `request` | |
| `approve`, `refuse`, `lift` | person | `request` | |
| `record` | person | | `request`, `before`, `limit` |
| `runs` | person, reflex | | |
| `open-run` | reflex | | `task` or `conversation` |
| `close-run` | person, reflex | `run` | |
| `notify` | reflex | `notice` | `key`, `task`, `conversation` |
| `arrivals` | reflex, senses | | `limit`, `wait` |
| `confirm` | reflex, senses | `ids` | |
| `read` | senses, run | `account`, `action` | `input` |
| `self` | run | | |
| `act` | run | `account`, `action` | `input`, `key`, `reason`, `until` |
| `withdraw` | run | `request` | |

With `-` in place of the arguments, the request is one JSON object on stdin.
Its fields are the arguments and options above, spelled with `_` for `-`.
On the socket the operation is the field `op`. `to` and `ids` are lists,
`input` is an object, `limit`, `before`, `wait`, `per_day` and `rule` are
numbers, and the others are strings. On the command line `--to` can be
repeated, and `--input name=value` once for each field. A field the operation
does not know is refused.

`connect` and `rekey` ask for the keys on the terminal. With `-` they come in
the object `keys`, for Slack `bot` and `app`.

`act` needs a `key`; see [requests and consent](requests.md). Its `until` is
when the request loses its point, as a time with an offset or as `+30m`,
`+2h` or `+3d`. It shortens how long a question waits and never prolongs it.

A request is named by its number, such as `12`. `approve` needs the version
that was read too, `12@1`.

`notify` takes `delayed`, `stopped`, `stuck` or `paused`, and the same `key`
says it only once. `arrivals` with `wait` answers as soon as something
arrives, or after so many seconds, at most 300.

`--text` with any operation prints the answer for a person.

## Answers

| Operation | Answer |
| --- | --- |
| `act`, `withdraw` | `request`, and `repeat`, true when the request was there already |
| `approve`, `refuse` | `request` |
| `requests` | `requests`, the newest first, and `more` |
| `request` | `request`, its `content` while it is kept, and its `record` |
| `read` | `account`, `action` and the `result` |
| `arrivals` | `arrivals` as in [talking and listening](conversation.md), and `more` |
| `confirm` | `confirmed` and `unknown`, the ids that were not waiting |
| `open-run` | `run` with `id`, `subject`, `opened`, `socket` and `directory` |
| `self` | `run` with `id`, `subject`, `opened` and, for a conversation, where it is |
| `accounts` | `accounts`, each with `name`, `kind`, `listening` and `actions` |
| `record` | `record`, the newest last, and `more` |
| `rules` | `rules`, each with its `number` and the `rule` in words, and the `file` |

| Field of a request | Value |
| --- | --- |
| `id`, `ref` | Its number, and the number with the version of the question |
| `state`, `why` | Where it stands, and a code that says why, or null |
| `subject` | The work it belongs to, `task:…` or `conversation:…` |
| `account`, `action`, `summary` | What was asked for |
| `target` | `id` and `name` of where it goes |
| `reach` | Null, or `kind`, `people`, `outside` and `apps` that see it |
| `class` | `read`, `private`, `final` or `reaching` |
| `notifies` | Whom it notifies |
| `reason` | The assistant's, or null |
| `decided`, `decided_at` | By what it was decided, and when. `by` is `class`, `rule`, `person` or `earlier_answer` |
| `reference` | `id` and `link` of the result, or null |
| `earlier` | The number of the same request made before, when that one may have been done |
| `created`, `updated`, `expires` | Times |

## Errors

A failure exits nonzero and prints
`{"error": {"code": "...", "message": "..."}}`. Compare the code. The message
is for people, can change and never contains what was sent. With `--text` it
goes to stderr instead. A request that was refused or failed is no failure of
the command; its `state` says so.

| Code | Meaning |
| --- | --- |
| `malformed_request` | The operation, a field or a value is missing or wrong |
| `not_allowed` | This entrance, or this run, may not do that |
| `unknown_account`, `unknown_action`, `unknown_target` | Nothing has this name |
| `unknown_request`, `unknown_run`, `unknown_rule` | Nothing has this number or id |
| `key_reused` | The key was used for a different request |
| `too_many_waiting` | No more questions can wait, or none of this work |
| `too_often` | This work asked or read too much within the hour |
| `forbidden` | A rule forbids this reading |
| `rules_unusable` | The person has to mend the rules first |
| `not_waiting` | The request has no open question, or no refusal to lift |
| `stale_version` | The question changed since the version named |
| `run_ended` | The run was closed |
| `service_refused` | The service refused; its own code is in the message |
| `missing_permission` | The app to connect lacks permissions, which the message names |
| `service_unreachable` | The service could not be reached, and nothing was sent |
| `account_exists`, `one_account_only` | No such account can be added |
| `account_differs` | The new keys belong to another account |
| `master_key` | The key to the vault is missing or wrong |
| `not_running`, `already_running` | No Gate runs, or one does already |
| `skill_conflict` | The installed skill was edited |
| `invalid_configuration` | The directory or `settings.toml` cannot be used |
| `unsupported_data` | A newer version wrote the data |
| `storage_error`, `io_error` | The database or the file system failed |

## Where things live

`AKASHA_GATE_DIR` names Gate's directory,
`~/.local/share/akasha-gate` when unset. Gate closes it to other accounts. A
path too long for a socket is refused.

The vault in it is encrypted. Its key is in the login keychain on macOS,
where Gate makes one on its first start. Elsewhere it is handed over in
`AKASHA_GATE_KEY`, which macOS refuses.

## Installing the skill

`install skills <dir>` writes `akasha-gate/SKILL.md` below `dir` and returns
`{"installed": ["akasha-gate"], "unchanged": []}`. A file that is already
identical is listed as `unchanged`. One that differs is left as it is, and
the command fails with `skill_conflict`.
