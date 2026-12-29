# Akasha Gate

Akasha Gate is the only way from your assistant to the outside, within
limits you set.

An assistant that can post in Slack can also post the wrong thing to the
wrong people, and text it read somewhere can talk it into doing so. Gate
keeps the keys where the assistant cannot reach them. The assistant asks,
Gate decides. What only you see happens at once. What reaches others follows
your rules first. Where no rule decides, a model may let pass what follows from
your own words, and the rest waits for you. Everything is recorded, and nothing
is sent twice.

Gate is a component of [Akasha](https://github.com/akasha-app/akasha), which
starts the assistant, asks the model and shows you what waits. Gate itself talks
to no model and works without Akasha too: whatever nobody judges waits for your
command.

Gate is also the secretary's ear. What you write to it in Slack is kept
before Slack is told that it arrived, and comes up again until somebody has
taken care of it.

It also works in GitHub, ClickUp and Slite, in your name, and hands over what
changes there.

**First version, experimental.** It was built and tested against
stand-ins. Slack was tried only briefly with a real workspace, GitHub,
ClickUp and Slite not yet with a real account; see
[what is untested](#what-is-untested).

## Install

With [Homebrew](https://brew.sh), on macOS with Apple Silicon or Linux on
x86_64 or ARM64:

```sh
brew install akasha-app/tap/akasha-gate
```

With Nix on the same systems, or with a current stable Rust and a C compiler,
from a checkout:

```sh
nix profile install .
cargo install --locked --path .
```

Without any of these, download the archive for your platform and the
matching `.sha256` file from [GitHub Releases](https://github.com/akasha-app/akasha-gate/releases).
In a directory containing only that pair, run

```sh
shasum -a 256 -c ./*.sha256
tar -xzf ./*.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 akasha-gate-*/akasha-gate "$HOME/.local/bin/akasha-gate"
"$HOME/.local/bin/akasha-gate" --version
```

Put `$HOME/.local/bin` on the agent's `PATH`. The macOS release uses a
self-signed certificate. See [signing and trust](docs/release.md#macos-signing).

To teach an assistant how to use it, install its skill:

```sh
akasha-gate install skills "$HOME/.claude/skills"  # Claude Code
akasha-gate install skills "$HOME/.agents/skills"  # Codex
```

## Connect Slack

Start with a Slack workspace nobody else is in. Run Gate and leave it running:

```sh
akasha-gate serve
```

### With one token

1. On <https://api.slack.com/apps>, under *Your App Configuration Tokens*,
   generate a token for the workspace and copy the *Access Token* (`xoxe.…`). It
   lasts 12 hours, and Gate does not keep it.
2. In another terminal, let Gate make the app. The token is asked for and not
   shown:

   ```sh
   akasha-gate set-up studio http://localhost:4174/slack --text
   ```

3. Open the `link` of the answer and press *Allow*. Your browser then goes to an
   address on your own computer. When nothing listens there it shows an error;
   the address it shows is what you need. Within 10 minutes, hand over the
   `state` and `code` in it:

   ```sh
   akasha-gate set-up-done STATE --code CODE --text
   ```

A program that has a page for the browser to come back to can do the last step
for you; see [the command](docs/spec/command.md). Gate removes the app again when
you do not finish.

### With an app made by hand

1. Print the definition of the app and create it on
   <https://api.slack.com/apps> with *Create New App*, *From a manifest*:

   ```sh
   akasha-gate manifest
   ```

2. Install the app to the workspace and copy its *Bot User OAuth Token*
   (`xoxb-…`). Under *Basic Information*, *App-Level Tokens*, generate one
   with the scope `connections:write` (`xapp-…`).
3. In another terminal, connect. `--person` is your member ID, from *Copy
   member ID* in your Slack profile. The tokens are asked for and not shown:

   ```sh
   akasha-gate connect studio --person U012AB3CD --text
   ```

### Either way

The answer names the workspace, the app and you. The app greets you in a direct
message. Invite it to the channels it should know about: `/invite @Akasha`.

To undo it, run `akasha-gate disconnect studio`. The app stays in Slack;
delete it on <https://api.slack.com/apps>. To connect anew, also in another
workspace, add `--replace true` to `set-up`. The account goes on working until the
new connection stands.

## Connect GitHub

1. On <https://github.com/settings/tokens>, generate a *personal access token
   (classic)* with the scope `repo`. The fine-grained kind does not work: GitHub
   shows it no notifications. Give it an end date. Where an organization uses
   single sign-on, authorize the token for it.
2. The token is asked for and not shown:

   ```sh
   akasha-gate connect hub --kind github --text
   ```

What Gate does there appears as done by you. It comments and works on issues, and
it cannot merge, push, release or delete. What was there before is not handed
over; what comes from then on is, by your GitHub notifications. Connect it only
with an Akasha that knows [changes](docs/spec/changes.md): an older one takes
them for messages without a title or a place.

To keep something from the assistant, name a repository or a whole owner:

```sh
akasha-gate never hub "*" --to acme/payroll --to someone
```

## Connect ClickUp

1. In ClickUp, open *Settings*, then *Apps*, and generate a personal API token.
   It begins with `pk_`, can do all that you can, and has no end date.
2. The token is asked for and not shown:

   ```sh
   akasha-gate connect works --kind clickup --text
   ```

What Gate does there appears as done by you. It makes and changes tasks and
comments on them, and it cannot delete anything. What changes from then on in any
task you can see is handed over, under the same condition as for GitHub.

To keep something from the assistant, name a list, a folder or a space by its
path, or a whole workspace:

```sh
akasha-gate never works "*" --to "Studio/Payroll"
```

## Connect Slite

1. In the settings of Slite, open *API* and make a key. It opens everything you
   can read and edit.
2. The key is asked for and not shown:

   ```sh
   akasha-gate connect notes --kind slite --text
   ```

3. To let the assistant edit notes as well, allow that in the browser. Open the
   `link` this prints, and take `state` and `code` from the address it ends at,
   where no page has to be:

   ```sh
   akasha-gate set-up notes http://localhost:4174/slite --kind slite --text
   akasha-gate set-up-done STATE --code CODE --text
   ```

   Without this step it reads, writes new notes and changes titles.

What Gate does there appears as done by you. It edits single blocks of a note,
which you see before and after, and never replaces a whole text. It cannot
delete, archive or move a note. What changes from then on in any note you can
read is handed over, under the same condition as for GitHub.

To keep something from the assistant, name a channel by its title, or a note by
the ID that `notes.search` and `notes.list` show, such as `note:Xb2_kPq9`:

```sh
akasha-gate never notes "*" --to Payroll
```

## Live with it

```sh
akasha-gate status --text
akasha-gate requests --state waiting --text
akasha-gate request 12 --text          # the whole text and what happened
akasha-gate approve 12@1
akasha-gate record --text
```

You decide in Akasha's Desk or with the command. Nothing you write in Slack
approves a request; Gate only says there that something waits. To send your own
text instead, add it: `approve 12@1 --text="..."`. To be asked less, or never:

```sh
akasha-gate allow studio message.post --to "#proofs" --per-day 5 --until 2027-03-31
akasha-gate never studio "*" --to "#payroll"
```

The rules live in `rules.toml`, which you can also edit. What the model should go
by, you write in sentences into `policy.md`. Both are in Gate's folder,
`~/.local/share/akasha/gate`.

Requests that wait for you expire 24 hours after they are made, or sooner if
the assistant set an earlier deadline. Once a request is settled, Gate removes
its text on a periodic check after 90 days have passed since the request was
created. See [Configuration](#configuration) to change these defaults.

To remove a text that should not be kept, find what holds it and erase that:

```sh
akasha-gate erase --find "some words of it"
akasha-gate erase --ids request:12
```

## Configuration

To change Gate's settings, create `config.toml` in
`~/.local/share/akasha/gate`, or `$AKASHA_DIR/gate` when `AKASHA_DIR` is set.
Gate reads it at startup; restart Gate after editing it. The file and every
field are optional. Omitted fields use these defaults:

| Setting | Default | Controls |
| --- | --- | --- |
| `question_hours` | `24` | Request lifetime in hours; an earlier deadline wins |
| `questions` | `10` | Undecided requests across Gate, including those awaiting the model |
| `content_days` | `90` | Retention in days for settled request text and retained copies of your words |
| `arrivals` | `10000` | Arrivals from others waiting for Akasha |

All values must be positive integers. Unknown fields or invalid values keep
Gate from starting. Requests for the same subject share a limit of half
`questions`, rounded up.

Request text is removed only after settlement, using its creation time;
retained copies of your words use the time they were kept. Removal happens on
periodic checks. This does not erase request records or set a time limit on
unconfirmed arrivals.

Arrival overflow drops the oldest arrivals from others and reports a gap.
Your own arrivals and gap notices do not count towards this limit and are not
dropped by it.

See [rules and settings](docs/spec/rules.md#settings) for the full format.

## Keep the assistant out

Gate protects nothing from an assistant that runs as you without
confinement: it could use your side of the command, or read the keychain.
Whoever starts the assistant has to confine it so that it reaches

- the directory of its own run's socket, and nothing else of Gate's folder,
  `gate/` in `~/.local/share/akasha` or in the directory `AKASHA_DIR` names.
  The other components keep their folders beside it, so never open that
  directory as a whole
- neither the keychain nor Gate's process
- no network except what its model needs
- none of the services you connected to the assistant's own account

The last one is easy to miss. A signed-in Claude Code or Codex brings along
the Slack, Notion and other connections of your account, and could act there
in your name without asking Gate. Start Claude Code with
`--strict-mcp-config` and Codex with `--disable apps`. Codex reaches its apps
through the same host as its model, so limiting the network does not stop
them.

List what it may reach rather than what it may not. Until that is in place,
connect no account that matters.

The key to the vault lives in the login keychain on macOS. Another build of
`akasha-gate` is another program to the keychain, which then asks you
whether it may have the key. On a Linux server, hand it over in
`AKASHA_GATE_KEY`, which `akasha-gate key` prints; on macOS that variable is
refused, because every program you run could read it there. Without the key
the vault is lost, and you connect again with new tokens.

## What is untested

In one real workspace Gate connected, took in a message the person typed,
answered in its thread, and posted once to a private channel after the person had
agreed. Everything else was tried only against the stand-in, such as words in a
channel that name the app and the message that says how much waits. The status
that shows what the assistant does was seen in the direct message, and not yet
tried in a channel. Two things in particular rest on Slack's documentation, which is
silent or contradicts itself:

- **How a message looks that a program posted in your name.** Until that is
  known, anything in the direct message that shows a sign of a program, or
  lacks the sign of Slack's own apps, does not count as your words. The app
  says so in the thread. If that happens to messages you typed, this is why.
- **Whether Slack lets an app leave a mark in its messages.** Gate uses it
  to find out whether a message arrived when the connection broke. Without
  it, Gate compares the text instead.

Connecting with one token was tried with a script that made the same calls to
Slack, and not yet with Gate itself. Removing an app that was not connected, and
asking Slack which app a connected account uses, were tried only against the
stand-in.

Slack does not say either whether an app may show its status in a channel
without being an "agent" in its settings. Where it may not, you see no status
and everything else works the same.

One thing Gate cannot tell: when another program that holds your own Slack
token edits a message you typed, the new text counts as yours.

GitHub, ClickUp and Slite were built from their documentation and tried only
against stand-ins: not with a real account, a real token or their limits.
ClickUp does not say whether a comment counts as a change of its task. Where it
does not, you hear of it only with the next change. Slite does not say how soon
its search knows an edited note, nor what its server answers an edit with, so
that Gate looks into the note for whether it was made. None of them says what it
changes in an item by itself after Gate wrote there. Where that is more than the
time of the update, your assistant hears of something it did itself as if it
were news.

Nor were these tried: workspaces that are shared or have very many members,
Slack's rate limits in practice, and a confined, signed-in assistant working
through Gate. Without Gate, signed-in Claude Code and Codex did stay confined
on macOS. That `--disable apps` keeps Codex from calling an app was not tried,
only that its log no longer named any.

## Read more

- [Concept](docs/concept.md): what Gate is, for whom and what it leaves to
  others
- Specification: [requests and consent](docs/spec/requests.md),
  [talking and listening](docs/spec/conversation.md),
  [rules and settings](docs/spec/rules.md) and
  [the command](docs/spec/command.md)
- [Decisions](docs/adr/) behind them

## Develop

Enter `nix develop` and run `just ci` for formatting, lint and tests.
[AGENTS.md](AGENTS.md) holds the project's conventions.

## License

MIT. See [LICENSE](LICENSE).
