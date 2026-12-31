# DevFlow

[简体中文](README.md) · English

DevFlow is a local desktop app for software development across repositories and platforms. Break down a requirement on a canvas, connect dependencies, assign work to people or agents, and review the code, changed lines and evidence from each task. The desktop app and CLI share one SQLite database.

## What you can do

| Area | Capabilities |
| --- | --- |
| Planning | Set task breakdown rules for custom workflow categories and override them per workflow. Drag tasks into place, preview natural language edits and create subflows. |
| Development targets | Link multiple folders or Git repositories to a project group. Choose Develop, Reference only, or Skip for each target and adjust these settings for individual tasks. |
| Execution | Run any ready task, choose manual, semi-automatic or automatic scheduling, or dispatch parallel work with Swarm. |
| Plans | Compare active, candidate and historical plans by target. Review revisions, source links, snapshots, diagrams and acceptance results. |
| Delivery | Isolate changes with Git worktrees, verify integrations, resolve conflicts and recover interrupted work. Save snapshots, publish versions, archive and restore workflows. |
| macOS activity | Keep DevFlow in the menu bar after closing the window. Press ⇧⌘J for progress and pending actions, or ⌘Q to quit. |

Explore the [DevFlow roadmap](ROADMAP.md#planned-features).

## Language

Click the project group at the top left. Below **Appearance**, select **Follow system**, **简体中文** or **English** under **Language**. The preference applies to all project groups, the main window, macOS menus, the activity panel and new notifications. Follow system uses Simplified Chinese for Chinese locales and English otherwise. Existing names, notes, user content and evidence retain their original language.

Choose a language per command with `devflow --lang en-US workflow --help` or `devflow --lang zh-CN workflow --help`. Set `DEVFLOW_LANG` for a shell. The CLI otherwise consults `LC_ALL`, `LC_MESSAGES` and `LANG` in order. The `--roles` option accepts `develop,reference,skip`. In JSON, preserve the corresponding stored values `开发`, `仅参考` and `跳过`. Use the exact frozen check names in delivery reports.

## Build and run

The main desktop client targets macOS 13 or later. Install Git, Xcode developer tools with Swift, a Rust toolchain supporting the 2024 edition, Node.js and npm.

```sh
git clone https://github.com/godyup6/DevFlow.git
cd DevFlow
npm ci
npm run dev
```

The development command builds the CLI before launching Tauri. If you installed Rust with rustup, run `source "$HOME/.cargo/env"` to make Cargo available in the current shell.

To create and open a locally signed bundle containing the app, CLI and DevFlow Skill, run the following from the repository root.

```sh
npm run build
open "./DevFlow Desktop.app"
```

## CLI

You can build the CLI separately. Run these commands from the repository root.

```sh
cargo build --locked -p devflow-cli
devflow="./target/debug/devflow"
export DEVFLOW_LANG=en-US
"$devflow" project list --json
"$devflow" workflow list --all
```

For a packaged build, set `devflow="./DevFlow Desktop.app/Contents/Resources/devflow"`. Copy the workflow ID from the list.

```sh
workflow_id="replace-with-workflow-id"
"$devflow" workflow get --id "$workflow_id"
"$devflow" workflow tree --id "$workflow_id"
"$devflow" workflow versions --id "$workflow_id"
"$devflow" workflow latest --id "$workflow_id"
```

Use `workflow get` for the current draft and `workflow latest` for the most recent published snapshot. To give several agents the same input, publish the workflow and add `--version <number>` to the latter command.

## Connect an agent

In the project group's agent settings, select a provider and configure its Skill and local session integration. DevFlow supports Codex, Claude Code, Antigravity and custom agents. Original-session delivery for Claude Code and Antigravity is experimental. For manual setup, set `DEVFLOW_CLI` to the absolute executable path and load the [DevFlow Skill](skills/devflow/SKILL.md).

An agent can create a workflow from a request like this one.

> Use $devflow to redesign the note list for Paper Moon Notes, a fictional notebook app. Follow the group's existing development and reference targets. Define the title, summary and last-edited fields, then work on the list and category filters in parallel. Verify that edits persist after restart. Keep the list layout and add a two-column grid as an alternative. Show me the tasks and dependencies and wait for my confirmation before saving the draft.

Read the latest `revision` from `workflow list` before writing. Use `--dry-run` to preview edits and the same `--request-id` for the preview, commit and retries. On a revision conflict, reread the draft and reconcile changes.

The [English agent guide](skills/devflow/references/english.md) covers project selection, authoring, Swarm, permission requests, handoffs, review and delivery. Detailed command references in Chinese include [projects](skills/devflow/references/projects.md), [authoring](skills/devflow/references/authoring.md), [execution](skills/devflow/references/execution.md), [Swarm](skills/devflow/references/swarm.md) and [acceptance](skills/devflow/references/acceptance.md).

## Local data

Each task uses at most one execution worktree per platform and Git repository across development, handoffs, independent verification and repairs. **Git worktree policy** defaults to a separate checkout per task. The parent agent or subflow owner can select sequential sharing for test scenarios on the same workflow, platform and repository. Use a node override for work that needs to run in parallel. The policy applies to newly queued tasks. See the [agent guide](skills/devflow/references/english.md) for CLI and JSON settings.

Open **Worktree storage** in the project picker to review and select worktrees or rebuildable caches. Use `git worktrees` for a CLI preview. Before each new checkout, DevFlow estimates the space required and reserves an additional 2048 MiB by default. Adjust this in the project's environment settings. On supported macOS volumes, identical files can share data blocks through copy-on-write. Clone totals show logical file sizes.

**Automatically clean up accepted worktrees** is on by default in project settings. After acceptance, DevFlow checks superseded copies and rebuildable subtask caches. Queued shared tasks keep their build caches. Cleanup runs in the background when all direct dependents pass, when the workflow finishes, or when the parent accepts the integrated subflow. Periodic desktop checks also cover worktrees accepted at least 24 hours ago.

Failed worktrees expire 7 days after the last failure by default. Set retention to 0–365 days per project, with 0 disabling expiry. The desktop app checks at startup and every 6 hours. Queuing a fresh retry triggers immediate cleanup of the previous workspace. Choose **Reuse workspace** or pass `--reuse-workspace` to continue from the previous attempt.

DevFlow clears rebuildable caches and verifies the Git snapshot, patch, delivery record and worktree contents. It retains worktrees with later edits, local files, extra commits, active users or code links that cannot be moved. Run history shows the cleanup outcome.

After cleanup, choose **Open accepted worktree** in run details or use `git restore-workspace --run <run-id>` to restore an isolated copy of the original snapshot. Reopening reuses the copy. With automatic cleanup enabled, the copy becomes eligible for inspection 24 hours after restoration.

On macOS, DevFlow uses `~/Library/Application Support/DevFlow/devflow.sqlite3` by default. The sibling `CodeLinks/` directory contains links and snapshots. Use `project backup` to back up the database and save associated repositories and files separately.

For an isolated development database, run the following commands in the same shell. Query it with `"$devflow" --db "$DEVFLOW_TEST_DB" workflow list`.

```sh
export DEVFLOW_TEST_DB="$(mktemp -d)/devflow.sqlite3"
npm run dev
```

## Repository layout

| Directory | Responsibility |
| --- | --- |
| [apps/desktop](apps/desktop/) | Tauri 2 client, JavaScript canvas, Rust bridge and macOS menu bar |
| [crates/devflow-core](crates/devflow-core/) | Workflow validation, SQLite storage, scheduling, plan revisions and Git integration |
| [crates/devflow-cli](crates/devflow-cli/) | Commands for terminals and agents |
| [crates/devflow-runner](crates/devflow-runner/) | Agent processes, session delivery, composition and task execution |
| [crates/devflow-host](crates/devflow-host/) | System directories, tools, process management and file opening |
| [locales/en-US](locales/en-US/) | English desktop, native, CLI, diagnostic and agent resources |
| [skills/devflow](skills/devflow/) | Agent instructions, examples and delivery protocol |
| [apps/nsh-prototype](apps/nsh-prototype/README.md) | Separately built macOS prototype with mock data |

## Developer checks

```sh
npm run check:i18n
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```
