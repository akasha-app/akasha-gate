# Akasha Gate

Akasha Gate is the only way from your assistant to the outside, within
limits you set.

An assistant that can post in Slack can also post the wrong thing to the
wrong people, and text it read somewhere can talk it into doing so. Gate
keeps the keys where the assistant cannot reach them. The assistant calls a
tool, and Gate works out what that would do, whom it would reach and in whose
name. Then it asks the hooks you gave it, does what they let pass, once, and
records everything.

**Gate judges nothing itself.** A hook is a program of yours, or a part of the
program that runs Gate. Without one, whatever is asked for is done. Do not
connect an account that matters before you have a hook that decides.

Gate is a component of [Akasha](https://github.com/akasha-app/akasha), which
runs it within itself, starts the assistant and brings the hook that asks a
model and you.

Gate is also the secretary's ear. What you write to it in Slack is kept
before Slack is told that it arrived, and comes up again until somebody has
taken care of it.

It also works in GitHub, in your name, and hands over what changes there. Any other
service with an MCP server can be connected by its address from the page of a program
that runs Gate, and Linear, Gmail, Google Calendar, ClickUp and Slite by their names.
News arrives from one where its description says which of its tools lists them, which
so far those of Gmail and Google Calendar do.

**First version, experimental.** It was built and tested against
stand-ins. Slack was tried only briefly with a real workspace, and GitHub
with a real account; see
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

The answer names the workspace, the app and you. Invite the app to the channels it should know about: `/invite @Akasha`.

To undo it, run `akasha-gate disconnect studio`. The app stays in Slack;
delete it on <https://api.slack.com/apps>. To connect anew, also in another
workspace, add `--replace true` to `set-up`. The account goes on working until the
new connection stands.

## Connect GitHub

### With an app of yours

1. On <https://github.com/settings/developers>, under *OAuth Apps*, register a new
   one. Its *Authorization callback URL* is `http://localhost:4174/github`; name
   and homepage are up to you. *Expire user access tokens* can stay on. Generate a
   *client secret*. A GitHub App does not work: GitHub shows it no notifications.
2. Begin with the *Client ID* and the secret, which are asked for and not shown.
   Where tokens expire, Gate keeps both in its vault to renew them:

   ```sh
   akasha-gate set-up hub http://localhost:4174/github --kind github --text
   ```

3. Open the `link` of the answer and press *Authorize*. As with Slack, your browser
   then goes to an address on your own computer that holds the `state` and `code`:

   ```sh
   akasha-gate set-up-done STATE --code CODE --text
   ```

Where an organization limits which apps may see it, one of its owners has to
let yours in.

If `accounts` shows the trouble `sign_in_ended`, GitHub renews the sign-in no more.
Add `--again true` to `set-up` in place of the `--kind`, and sign in once more. The
account stays the same. Do so as well where a call fails with `missing_permission`:
the account was connected before Gate asked for the boards of GitHub Projects, and
works for all but them.

### With a token made by hand

1. On <https://github.com/settings/tokens>, generate a *personal access token
   (classic)* with the scopes `repo` and `project`. The fine-grained kind does not work: GitHub
   shows it no notifications. Give it an end date. Where an organization uses
   single sign-on, authorize the token for it.
2. The token is asked for and not shown:

   ```sh
   akasha-gate connect hub --kind github --text
   ```

### Either way

What Gate does there appears as done by you. Your assistant gets the tools of
GitHub's own MCP server, and with them **it can merge, push and delete files and
whole repositories, wherever you can**. Only your hooks limit that, so connect no
GitHub account that matters without one. What was there before is not handed over;
what comes from then on is, by your GitHub notifications.

[Not everything was tried](#what-is-untested) with the real GitHub.
[Trying GitHub](docs/try-github.md) leads through a first time of your own, in a
repository made for it.

To undo it, run `akasha-gate disconnect hub`, and revoke the app on
<https://github.com/settings/applications> or delete the token.

## Decide what may happen

Name a program in `config.toml`, in `~/.local/share/akasha/gate` or, when
`AKASHA_DIR` is set, in `$AKASHA_DIR/gate`:

```toml
[[hooks]]
name = "mine"
run = ["/usr/local/bin/may-it"]
on = ["out"]
```

Gate starts it before every call, with what is to happen as JSON on its stdin,
and does nothing unless it answers. This one lets the assistant read, and write
to you, and nothing else:

```sh
#!/bin/sh
jq -c 'if .known.reads_only == true or .known.targets[0].name == "person"
  then { answer: "pass" }
  else { answer: "stop", code: "not_agreed" } end'
```

A hook can also write the text anew, and be asked about what comes back and what
arrives. [Hooks](docs/spec/hooks.md) has the whole format and every other
setting. Gate reads the file when it starts; one it cannot use keeps it from
starting.

## Live with it

```sh
akasha-gate status --text
akasha-gate requests --state waiting --text
akasha-gate request 12 --text          # the whole text and what happened
akasha-gate record --text
```

The command shows and connects; it calls nothing and answers for no hook. A call
that no hook answers ends after seven days, or sooner if the assistant said so.
Texts of calls are removed 90 days after the call was made, unless you set
another time.

To remove a text that should not be kept, find what holds it and erase that:

```sh
akasha-gate erase --find "some words of it"
akasha-gate erase --ids call:12
```

## Run it within a program

The package `akasha-gate` is a library too. Start a `Gate` with a folder, a key,
the connectors you want, your hooks and the names of whoever takes the events.
Then call tools, open runs for an assistant, and fetch and confirm what arrived.
[`tests/embedding.rs`](tests/embedding.rs) shows it at its smallest;
[calls](docs/spec/calls.md), [hooks](docs/spec/hooks.md) and
[events](docs/spec/events.md) say what it promises. Its `router()` goes into
the site of your program: the assistant finds its tools there over MCP, and you
connect accounts from a page of yours that never sees a key. An AI you did not
start, such as an assistant in another application, can ask there to be let in,
and you say which tools it is shown. Your program brings the page that asks you,
and has to keep [what it promises](docs/spec/site.md#what-the-page-has-to-do);
see [within a program's site](docs/spec/site.md). Call `harden()` first: it
keeps other programs from reading the keys out of yours, as far as the system
allows.

To test your program, name the package among your `dev-dependencies` once more
with the feature `testing`. It brings a made-up service whose accounts reach
nothing and nobody and can lose their sign-in, and a way to end a question to your
hook as Gate would. It also leads the connector of GitHub, and that of each
service whose description comes with Gate, to a stand-in of your own on the same
machine. A Gate built with it never opens your keychain: give it a key.
[`tests/testing.rs`](tests/testing.rs) shows how. Nobody can bring a connector of
their own, since it would be handed the keys.

## Keep the assistant out

Gate protects nothing from an assistant that runs as you without
confinement: it could use your side of the command, or read the keychain.
Whoever starts the assistant has to confine it so that it reaches

- nothing of Gate's folder, `gate/` in `~/.local/share/akasha` or in the
  directory `AKASHA_DIR` names. The other components keep their folders beside
  it, so never open that directory as a whole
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

Gate was rebuilt around hooks since it was last tried with a real Slack; what
follows about Slack was seen with the version before. Since then Slack was tried
only against a stand-in.

In one real workspace Gate connected, took in a message the person typed,
answered in its thread, and posted once to a private channel after the person had
agreed. Everything else was tried only against the stand-in, such as words in a
channel that name the app, changing or removing a message, and showing a
status. Two things in particular rest on Slack's documentation, which is
silent or contradicts itself:

- **How a message looks that a program posted in your name.** Until that is
  known, anything in the direct message that shows a sign of a program, or
  lacks the sign of Slack's own apps, does not count as your words. If that
  happens to messages you typed, this is why.
- **Whether Slack lets an app leave a mark in its messages.** Gate uses it
  to find out whether a message arrived when the connection broke. Without
  it, Gate compares the text instead.

Connecting with one token was tried with a script that made the same calls to
Slack, and not yet with Gate itself. Removing an app that was not connected, and
asking Slack which app a connected account uses, were tried only against the
stand-in.

One thing Gate cannot tell: when another program that holds your own Slack
token edits a message you typed, the new text counts as yours.

GitHub was built from its documentation and the source of its MCP server. It was
tried by hand with a real account: signing in with an app, reading, and making,
changing and closing an issue. Opening a pull request, the renewal of a token, the
boards of GitHub Projects and GitHub's limits were tried only against a stand-in. The documentation does not say what it changes
in an item by itself after Gate wrote there. Where that is more than the time of
the update, your assistant hears of something it did itself as if it were news.

Using a server by [its description](docs/spec/described.md) was built from the protocol,
and the descriptions that come with Gate from what the services document and say to
anybody. With Linear, signing in, reading its list of tools and listing the
inbox were tried by hand. All else was tried only against a stand-in, and nothing with
Gmail, Google Calendar, ClickUp or Slite.

Letting an AI in was tried with the official MCP client for JavaScript, against
a Gate with a made-up service, and with no application yet.

Nor were these tried: workspaces that are shared or have very many members,
Slack's rate limits in practice, and a confined, signed-in assistant working
through Gate. Without Gate, signed-in Claude Code and Codex did stay confined
on macOS. That `--disable apps` keeps Codex from calling an app was not tried,
only that its log no longer named any.

## Read more

- [Concept](docs/concept.md): what Gate is, for whom and what it leaves to
  others
- Specification: [calls](docs/spec/calls.md), [hooks](docs/spec/hooks.md),
  [events](docs/spec/events.md), [within a program's site](docs/spec/site.md) and
  [the command](docs/spec/command.md)
- [Decisions](docs/adr/) behind them

## Develop

Enter `nix develop` and run `just ci` for formatting, lint and tests.
[AGENTS.md](AGENTS.md) holds the project's conventions.

## License

MIT. See [LICENSE](LICENSE).
