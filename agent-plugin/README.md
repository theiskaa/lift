# Lift agent plugin

Teach an agent to use the local Lift CLI for iOS builds and TestFlight delivery. The skill covers project selection, dry runs, detached workers, receipts and upload recovery. It uses the agent’s existing terminal access. [Skill instructions](skills/lift/SKILL.md)

The curl installer registers the skill for Codex in `~/.agents/skills/lift` and Claude Code in `~/.claude/skills/lift` (or under `CLAUDE_CONFIG_DIR`). The entries load `lift skill show` from the installed binary. After a source or Homebrew installation, run `lift skill install` and start a new agent session. To remove the entries, run `lift skill remove`.

For plugin development, open Claude Code with `claude --plugin-dir ./agent-plugin` from the Lift checkout. The portable manifest and Claude Code manifest expose the same skill. Choose either standalone skill registration or plugin loading in an agent session.

Try asking: “Use Lift to show the build plan for this checkout.” Expect the agent to identify the project and run `lift build --dry-run`. The preview leaves build history unchanged.

To try the plugin catalogs from a checkout, run the matching pair of commands from the repository root:

```sh
codex plugin marketplace add .
codex plugin add lift@lift
```

```sh
claude plugin marketplace add "$PWD"
claude plugin install lift@lift
```
