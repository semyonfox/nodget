# Using Nodget from an agent

Nodget lets an agent find, check and run ordinary tools on its own, and leaves
anything unusual to a person or their rules.

## Check and trust

```bash
nodget check npm:prettier                 # one line
nodget check npm:prettier --details       # everything known
nodget run --trust npm:prettier -- --check .
nodget trust npm:prettier --reason "the formatter this project uses"
```

`check` never runs anything and never asks. With `--json` it answers with
`nodget.check/1`, which always has these fields:

| Field | Holds |
| --- | --- |
| `verdict` | `fine`, `look_first`, `blocked` or `not_checked`, with exit codes 0, 10, 11 and 15 |
| `summary` | The same in a sentence |
| `tool`, `version` | What was checked. No version when none could be picked |
| `trusted` | Whether it runs here already |
| `agent_may_trust` | Whether `nodget trust` works for an agent |
| `concerns` | Why to look first, each with a `kind` and a `text` |
| `next` | The commands to go ahead with |
| `details` | Null, or with `--details` the publisher, install scripts, changes since the version allowed here, notices and more |

### What an agent can trust

An agent's trust counts in the project it was given in, which is the nearest
folder with a `.git`, and covers routine updates. It is refused, with exit code
10, for:

- a name close to a much more used one
- a package that first appeared less than three months ago, or whose source does
  not say, which includes Go, Git repositories and GitHub releases
- a release less than a day old
- a new publisher, or a new package that came with an update
- install scripts, and Python packages that have to be built
- installing a command, because that is for the whole computer
- a tool that osv.dev could not be asked about
- a tool that one of your rules names

A person can go ahead with all of these, with `nodget approve` or `nodget trust`
in a terminal. Reported malware runs for nobody.

Trust is in `trust.toml`, beside your rules:

```toml
[[trust]]
tool = "npm:prettier"
version = "3.10.3"
publisher = "jlongster and lydell, through GitHub Actions"
given_by = "agent"
name = "claude-code"
at = "2026-12-29T21:04:11Z"
project = "/home/ada/code/site"
reason = "the formatter this project uses"
```

Remove `project` to make it count everywhere. Delete the entry, or run
`nodget trust --forget npm:prettier`, to be asked again. `nodget rules set
agent-trust off` leaves all trust to people and stops what agents trusted
before. A project can do the same with `agent_trust = false` in
`.nodget/rules.toml`.

## What runs without trust

Two things run without that question, because they are your project's own
business. `nodget task` and a folder of your own run what is in the project.
`nodget add` changes the project's dependencies with its own manager. When nobody
is at a terminal it skips npm install scripts. Python packages without a wheel
can still run code while they are built, and so can a dependency fetched from
Git with npm before 11.9.

## Over MCP

```bash
claude mcp add nodget -- nodget mcp
codex mcp add nodget -- nodget mcp
```

The tools have the same names and answers as the commands. `trust` has the same
limits, and none of them can approve a plan.

For several new tools at once, call `prepare` with the folder and `add`. The person
then gets one `nodget approve` command for all of them, and `nodget trust` takes
the same plan numbers.

## From a shell

Add `--json`. Standard output then has one JSON document with a `schema` field
and Nodget never asks a question. When a tool runs, standard output is the
tool's own.

```bash
nodget search "convert heic to jpg" --json
nodget plan run npm:heic-cli@1.1.1 --json -- photo.heic
nodget apply p_0123456789abcdef --report report.json
```

| Exit code | Meaning | What to do |
| --- | --- | --- |
| 0 | Done, or the plan is already allowed | Go on |
| 2 | The command was written wrongly | Read the message |
| 10 | Nobody said yes yet | `nodget trust <plan>` if `agent_may_trust` is true and you know the tool. Otherwise show a person `nodget approve <plan>` and stop there |
| 11 | A rule refuses this tool | Choose another. Do not look for a way around it |
| 12 | No such name, or it could mean several things | Search by what the tool should do |
| 13 | This computer cannot run it | The message says what is missing |
| 14 | Something changed since the plan, or the plan is over a day old | Plan again |
| 15 | The source did not answer | Try later. Approved tools still run |
| 16 | A file does not match its hash | Do not retry. Tell the person |
| 17 | Another Nodget is changing the same tool | Try again in a moment |

A tool that ran keeps its own exit code, which can be one of these numbers.
`--report FILE` says who ended the run and why.

`--yes` is not an approval unless the person's own rules say so, and Nodget does
not take that change from a program. To let an agent use known tools everywhere,
a person runs `nodget rules allow`.

Nodget asks no question in a shell that an agent started, even when it looks like
a terminal. It knows Claude Code, Codex, Cursor, Gemini CLI and OpenCode by the
variables they set.

## What this does not stop

Nodget runs as you, and so does your agent. An agent that sets out to get round
Nodget can edit your rules or trust file, point `NODGET_RULES` at another one,
fake a terminal, or call npm itself. It can also trust an old, ordinary looking
package that is harmful and that nobody has reported. The rules stop mistakes and bad suggestions, not
an agent working against you. For that, run the agent under another account or
in a container, where both files are read-only.

## A skill to copy

```markdown
---
name: nodget
description: Find and run developer tools safely. Use before npx, uvx, pipx, bunx, go run or cargo install, and when you need a tool you have not used in this project.
---

1. If you do not know the exact name, run `nodget search "<what it should do>" --json`. Never guess a package name.
2. Run `nodget check <tool> --json`. Keep the `npm:` or `pypi:` part. Add `--details` only when the summary is not enough.
3. If `trusted` or `agent_may_trust` is true and you know the tool from more than its own page, run `nodget run --trust <tool> -- <arguments>`.
4. Otherwise run `nodget plan run <tool> --json -- <arguments>`, tell the person what the tool is and what its `concerns` say, and ask them to run `nodget approve <plan>`. Then `nodget apply <plan>`.
5. Never add `--yes`, never edit `rules.toml` or `trust.toml` by hand, and never fall back to npx or uvx when Nodget refuses.
6. For a package the project itself needs, use `nodget add <package>`. For the project's own tasks, use `nodget task`.
```

A skill that needs certain tools can carry them: `nodget prepare ./skill --add
pypi:ruff` writes `nodget.tools.json` beside `SKILL.md`, and `nodget prepare
./skill` gets the same files anywhere.
