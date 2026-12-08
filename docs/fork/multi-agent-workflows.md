# Multi-agent workflows

Fork-only. Tracking issue: https://gitea.xetk.co.uk/xetk-forks/zed/issues/220

A **workflow** is a tree of agent threads. When an agent starts another thread
with the `create_thread` tool, Zed records the calling thread as the new
thread's parent. A thread with no recorded parent is the root of its workflow.

## Show Workflow Graph

Run **agent: show workflow graph** from the command palette, or pick **Show
Workflow Graph** from the thread's menu in the agent panel. Zed opens the
workflow of the active thread in the A2UI preview pane:

- one node per thread, one row per level, with lines from each parent to its
  children;
- each node shows its agent and, for threads open in Zed, the model it runs
  (for example "Zed Agent · Claude Opus 5.5"), so the orchestrator and the
  workers' models are visible at a glance;
- the node's colour shows its status: running (pulsing), needs approval, done,
  failed or idle;
- subagents of threads that are open in Zed appear under their parent,
  labelled "subagent": the Zed Agent's `spawn_agent` subagents, and the
  subagents an external agent announces over ACP (for example Claude Code's
  own subagents);
- clicking a node opens that thread in the agent panel (a subagent opens its
  parent), switching to the project that holds it if needed.

The tab refreshes about once a second while it is open. Running the command
again for any thread in the same workflow brings that tab back.

## Show Agents Overview

Run **agent: show agents overview** from the command palette, or pick **Show
Agents Overview** from the thread's menu. Zed opens one tab with every
workflow that has a thread used in the last 24 hours (archived threads left
out), grouped under a heading per project (the folder names of each
workflow's root thread). Each project gets the same graph as **Show Workflow
Graph**, with one tree per workflow, most recently used first. The tab
refreshes about once a second, clicking a node opens that thread, and running
the command again brings the tab back.

## Over MCP (thread control)

With `agent.thread_control` on, the `zed-threads` MCP server offers:

- `list_threads`: each thread now has `parent_thread_id`.
- `get_workflow { id }`: the whole tree for any thread in it, as
  `{ root, nodes: [{ id, parent_thread_id, kind, title, agent, model, status, open }] }`.
  `kind` is `thread` or `subagent`. It is read-only and follows
  `agent.thread_control_projects` like the other read tools.

## Turning on `create_thread`

The Zed Agent's `create_thread` tool is behind the `create-thread-tool`
feature flag, off by default. This fork honours flag overrides in every build,
so turn it on in `settings.json`:

```json
"feature_flags": { "create-thread-tool": "on" }
```

or on the Settings Editor's **Feature Flags** page. Without it, agents can
only use `spawn_agent`, and graphs show those subagents but no child threads.

## Limits

- Only threads started with `create_thread` are linked as threads. Threads
  started by hand are separate roots. An external agent's subagents show only
  if the agent announces them with ACP `subagent_update` (Claude Code's
  adapter does), only while the parent is open, and one level deep.
- A thread started by a `spawn_agent` subagent has no recorded parent, because
  subagents have no sidebar entry.
- Saved threads report `idle` and no model; live status and model need the
  thread open in Zed. Subagents show no model. External agents that choose
  their own model show only the agent name.
- Lineage is stored in its own database table (`ThreadLineageDb`), apart from
  upstream's thread metadata. Deleting a thread leaves its children in place;
  they become roots.
