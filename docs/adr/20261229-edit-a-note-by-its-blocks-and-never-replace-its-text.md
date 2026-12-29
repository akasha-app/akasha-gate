# Edit a note by its blocks and never replace its text

Status: Proposed

## Context

A note in Slite is made of blocks, and holds more than Markdown can say: tables,
columns, places others commented on. Its REST API can only take a whole new text.
Whoever writes in the note meanwhile is overwritten, and what the new text leaves
out is gone. The server Slite runs for assistants changes single blocks, all at
once or not at all, but wants the person's leave besides the key that reads and
listens.

## Decision

Gate changes the text of a note only by its blocks. An edit names every block it
replaces or removes, and what it does not name stays as it is. Where Gate cannot
show that this is so, or the person did not give their leave to edit, it edits
nothing and never falls back to replacing the text.

The leave comes to an account that has its key already, by a setup in the
browser, and only from the person the key belongs to.

## Alternatives considered

- Replace the whole text in Slite's own format, which loses no block. Others
  who write between the reading and the writing would still be overwritten, and
  no document says that their comments keep their place.
- Do everything over the server for assistants, with one sign-in. No document
  says how it tells what others edited, so that nothing would arrive for certain.
- Leave editing to the person. The assistant could then not keep a note up to
  date, which is much of what notes are for.

## Consequences

- An account has two keys that the person gives in two steps. Without the second
  it reads, listens, writes new notes and changes titles.
- Between Gate's last look at a block and its edit somebody can still change that
  block, since Slite takes no condition with an edit.
