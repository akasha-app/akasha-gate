# Slite

An account of the kind `slite` acts with an API key of the person's own. What
Gate does there appears in their name, and every request says so.

## The key

The person makes it in the settings of Slite. It opens everything they can read
and edit. Gate has no code to delete, archive or move a note, and an action it
has no code for is refused.

## What can be done

An assistant can search notes, list those right below another or a channel, and
read them as Markdown. With consent it can write a note below another, and give
one another title or text.

All of this counts as reaching others and as final: Slite does not tell who can
read a note, so `reach` is unknown, and its history cannot be reached from
outside. A new text replaces the whole old one, and what Markdown cannot hold,
such as an embedded table, is lost with it; the request says so. A note is only
changed while it still is as the person saw it, and where it was.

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
