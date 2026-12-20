# slop-vacuum

My personal attemp to deal with the cleanup of all the throwaway files that agents create. It's nice to be cautious about what gets _deleted_ from your system, while still entrusting most of the legwork on agents.

I normally have strict deny/refuse rules about stuff like `rm -rf` command patterns, and I additionally have rules and guidelines in **AGENTS.md** files for agents to just escalate that to me so I can do the cleanup myself. Even then, you would still be running `rm -rf` and it would be more tragic if you end up deleting something important with your own hands because you did not notice some typo or syntax gotcha.

slop-vacuum is basically my attempt to have agents behave like _citizens_ in a town (the OS), and they are responsible for packing their own trash and putting it on a pick up place.
In this scenario, the human becomes a **waste collector**. Your responsibiltiy is to just move the slop to its eternal resting place while making sure nothing unexpected is thrown away into the void.

## Setup

macOS only for now, and you need [Rust](https://rustup.rs) to build it.

Start by installing `slopvac` with:

```bash
cargo install --git https://github.com/yethranayeh/slop-vacuum
```

Then paste [snippet.md](snippet.md) into your `AGENTS.md` or `CLAUDE.md`.

That should be it.

Afterwards, when an agent wants something gone, it would run this:

```bash
slopvac put --reason "old build" dist-old
```

and you would get a batch in `~/SlopVacuum` that you can personally review and delete:

```
20261220-113000-claude-code-a1b2/
  MANIFEST.json
  files/dist-old
```

To put things that _shouldn't_ have been in a sloppy vacuum in the first place, you can look at `MANIFEST.json` for its original path to unsloppify it.

### Codex

Codex can't write to `~/SlopVacuum` by default, so `slopvac put` gets blocked there. Add this to `~/.codex/config.toml` to allow it:

```toml
default_permissions = "slopvac"

[permissions.slopvac]
extends = ":workspace"

[permissions.slopvac.filesystem]
"~/SlopVacuum" = "write"
```

This keeps the normal workspace sandbox and only adds the pickup folder. It also means Codex _could_ change batches that are already in there. The snippet _kindly asks_ it not to, but the sandbox won't stop it.

## What it won't do

Slop Vacuum is **not** an agent harness. It is just a tool made with the intention to be used by agents for less _destructive_ cleanup of all their temporary outputs in the file system.

- It can't really stop an agent from running `rm`. The snippet _asks nicely_.
  - You should rely on your deny rules and your backups.
- It never empties `~/SlopVacuum`.
  - That's the _contract_ you sign with Slop Vacuum enterprises. You are the waste collector now. good luck.
