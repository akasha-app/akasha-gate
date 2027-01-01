# Hooks

Hooks decide what may happen. Gate asks them, writes down what they answered
and does no more and no less than that. A hook is a program that the person
names in Gate's settings, or a part of the program that runs Gate within
itself.

## What a hook is asked

- **Before a call is carried out** (`out`): what is called, by whom, and what
  the connector knows of it: where it goes, in whose name, who will see it, whom
  it notifies and the text as it will be sent. What Gate does not know is null,
  which is never harmless. What is not known to read is carried out like
  something that changes the world.
- **Before whoever called gets a result** (`result`): the call and what came
  back.
- **Before anybody gets what arrived** (`event`): the
  [event](events.md). What Gate itself tells, gaps and outcomes, goes before no
  hook.

It answers in one of three ways: it lets the thing pass, it writes it anew, or
it stops it with a code and, if it wants to, a word for whoever called. A call
written anew is worked out again, and the hooks after it see only the new one.

## What Gate promises

- The hooks of the settings are asked first, in the order in which they stand
  there, then those of the program. Each is asked once.
- Nothing goes past a hook. One that fails, takes too long or answers with
  something Gate cannot use stops a call with `hook_failed`, or with
  `bad_rewrite` where what it wrote cannot be called. An event it failed on
  is kept, and it is asked again later.
- An answer is on the disk before anything follows from it. After a stop Gate
  goes on with the first hook that has not answered, and asks the same question
  under the same name. An answer that was not written down in time is asked for
  again, and has to be the same.
- Where it takes longer than a minute from the question to the act, Gate looks
  again. If the call would now go elsewhere, reach more people or notify
  somebody else, or if something else or less is known of it, or the service claims something
  else of the tool, all hooks are asked anew, in a new `round`. A reading that is none any
  more is not carried out. The same happens when Gate starts with other hooks than before.
- A hook of the program that runs Gate can take days, and hears when its answer
  is no longer wanted. It can use Gate while it is asked.

## Settings

`config.toml` in Gate's folder is read when Gate starts. Every field can be left
out. A file Gate cannot use, or a field it does not know, keeps Gate from
starting.

| Field | Default | Meaning |
| --- | --- | --- |
| `content_days` | `90` | How long the texts of calls are kept. An event keeps its text until it is confirmed |
| `arrivals` | `10000` | How many events from others wait for each receiver |
| `hooks` | none | The programs that are asked |

`question_hours` and `questions`, which an earlier version knew, are taken and
mean nothing.

```toml
[[hooks]]
name = "desk"
run = ["/usr/local/bin/may-it", "--strictly"]
on = ["out", "event"]
seconds = 20
```

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | needed | Tells it from every other hook, in answers and in the ledger |
| `run` | needed | The absolute path of the program, and its arguments |
| `on` | all | What it is asked about: `out`, `result`, `event` |
| `seconds` | `20` | How long it may take |

## A hook that is a program

It is started for every question, as the account Gate runs as. It gets one JSON
object on stdin, writes one on stdout and exits with zero. Anything else counts
as a failure.

Every question has:

| Field | Value |
| --- | --- |
| `id` | Names the question. After a stop the same one comes again |
| `about` | `out`, `result` or `event` |
| `round` | Grows when the hooks are asked anew |
| `asked`, `until` | When it was asked, and until when Gate waits for all the answers |
| `heard` | The number of the last event Gate had |
| `service`, `account` | The kind of the account, and its `id` and `name` |
| `provenance` | `who` it comes from: `person`, `other`, `program`, `ai`, `gate` or `unknown`; the `user` and `name` at the service; the `call` that brought it about; and the hooks it was `rewritten_by` |

About a call it also has:

| Field | Value |
| --- | --- |
| `call` | Its id |
| `caller` | Its `kind`, `run`, `akasha`, `ai` or `person`; for a run its `id` and `subject`, for an AI its `id` and the `name` it gave itself |
| `tool`, `arguments` | What is called |
| `said` | What whoever called says about it, which nobody checked: `reason`, `key`, `goes_on`, `until` |
| `known` | What the connector knows, below, or null where it does not know the tool at all |
| `claimed` | What the service says of the tool, its `title` and whether it `reads_only`, each null where it says nothing. **Nobody checked it**, and it never stands in `known` |
| `earlier` | The same call made before, when that one may have been done |
| `outcome`, `result` | For `result` only: `done`, and what came back |

| Field of `known` | Value, or null where it is not known |
| --- | --- |
| `reads_only`, `reaches_others`, `undo` | Whether it only reads, whether others see it or are told, and whether it can be undone |
| `targets` | Where it goes: `id`, `name`, the ids of what that lies `within`, whether that is `complete`, and the `thread`. Where it is not, the place may lie in others too, or be one that goes by another `id` as well, so that no place can be ruled out |
| `reach` | Who sees it there: `kind`, how many `people` and `apps`, how many of them come from `outside`, and `members`. Where `public` is true anybody can see it, and nobody is counted |
| `as` | In whose name it appears there: `person`, as if the person had done it, or `app` |
| `notifies` | Whom it notifies, each with an `id` and a `name` |
| `summary`, `shows` | What it does in words, and the text as it will be sent |
| `text_at` | Points at the text in the arguments that a person may write anew, as a JSON pointer |

About an event it has `event`, as [receivers](events.md) get it.

The answer is one of

```json
{ "answer": "pass" }
{ "answer": "stop", "code": "not_agreed", "say": "Ask again on Monday." }
{ "answer": "rewrite", "arguments": { "to": "#proofs", "text": "Dry." }, "say": "…" }
```

A `code` is made of lower-case letters, digits and `_`. `say` can be left out.
What is written anew stands whole, in `arguments`, `result` or `event`; of an
event only its `body` counts. The answer can repeat the `round`, and is then
refused if it is for another one.

The program does not get the key to the vault.
