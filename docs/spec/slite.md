# Slite

An account of the kind `slite` acts with an API key of the person's own, and
edits notes with their leave. What Gate does there appears in their name, and
every request says so.

## The key and the leave to edit

The person makes the key in the settings of Slite. It opens everything they can
read and edit. Gate has no code to delete, archive or move a note, and an action
it has no code for is refused.

Editing the text of a note takes the person's leave besides, which they give in
the browser with [`set-up`](command.md) once the account is connected. Only whom
the key belongs to can give it. Without it `note.edit` is refused with
`service_refused` and the reason `editing_not_set_up`, and all else works. It
stays with the account when the key is replaced. When Slite no longer takes it,
an edit fails with `signed_out` until the person gives it again.

## What can be done

An assistant can search notes, list those right below another or a channel, and
read them. With consent it can write a note below another, give one another
title, and edit its text.

Texts are in [SliteML](https://slite.com/help/gVdo4fnzxKZ-nN/SliteML-Reference),
the format of Slite, in which every block carries its ID when it is read.

`note.edit` takes a list of `edits`, which are made at once or not at all:

| Edit | What it does |
| --- | --- |
| `{"change": [IDs], "text": …}` | puts a text in the place of blocks that follow each other |
| `{"after": ID, "text": …}`, `{"before": ID, "text": …}` | adds beside a block |
| `{"text": …}` | adds at the end |
| `{"remove": [IDs]}` | removes blocks |

What no edit names stays as it is. The whole text is never replaced. An edit is
refused where the new text drops a comment, a table or the like from what it
replaces, and where Gate cannot make out the blocks of the note.

The person sees each block that is touched as it stands, beside what it becomes.
Lines that go begin with `-`, new ones with `+`, and those that only show the
place with a space. Everybody who can read the note finds in its history that it
was edited through Akasha Gate, and nothing else about why.

All of this counts as reaching others and as final: Slite does not tell who can
read a note, so `reach` is unknown, and its history cannot be reached from
outside. A title is only changed while the note still is as the person saw it and
where it was, and blocks while they and those the edit is placed by are. What
others write elsewhere in the note does not matter. Gate reads the blocks again
right before it edits them. Slite takes no condition with an edit, so that
somebody who changes the same block between that reading and the edit can still
be overwritten.

An edit counts as done only when the note shows it, whatever Slite answers.

A rule names a channel by its title, or a channel or a note by the ID that is
listed with it. The title of a note is refused, since the record keeps what a
rule names. `ask` and `never` hold for all that lies below. A place appears in
requests, arrivals and the record under the name of its channel, never under the
title of a note.

Where Gate cannot make out for certain what a note lies in, every `ask` and
`never` that could hold for it does.

## What arrives

Every note the person can read counts. A new note and one that was edited
[arrive](changes.md), some minutes late at times: Gate waits until Slite's search
knows where they lie. Slite does not say who edited a note, so that `user` and
`by` are null, and `for_person` is always false. Comments do not arrive.

A rule that says `never` for `note.get` in a place keeps what changes there from
Akasha too.
