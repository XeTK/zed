# The overseer thread

Fork-only. The overseer is one agent thread that watches your other agent
threads, reports what needs you, and messages or starts threads when you ask.
Zed treats any thread that runs on the agent named `Overseer` as the overseer.

## Set it up

1. Define the agent for Claude Code in `~/.claude/agents/overseer.md`, and give
   Claude Code the `zed --mcp` server (`claude mcp add --scope user`).
2. Turn on `agent.thread_control` in Zed's settings.
3. Add an agent server named exactly `Overseer`. `agent` picks the definition:

   ```json
   "agent_servers": {
     "Overseer": {
       "type": "custom",
       "command": "npx",
       "args": ["-y", "@agentclientprotocol/claude-agent-acp@0.119.2"],
       "default_config_options": { "agent": "overseer", "model": "opus" }
     }
   }
   ```

## Use it

- **Open it:** click **Overseer** at the top of the threads sidebar, or run
  **agent: open overseer**. The first time, this starts the thread in the
  current project. After that it goes to the same thread, whichever window or
  project it is in. Archive the thread to start afresh.
- **Repeat its check:** send it `/loop check the threads and report`. The
  sidebar row shows when the next check is, or how often it runs when you gave
  `/loop` an interval.
- **Stop the check:** click the stop button beside the time, or run
  **agent: stop overseer checks**. This sends the overseer a message, because
  only it can end its loop. The time disappears once it has.
- **Go to a thread it names:** click the thread's name in its report.

## See what it is running

The graph button on the sidebar row, or **Show Workflow Graph** with the
overseer's thread open, draws the overseer above the threads it started, claimed
or messaged. Each is marked **started** or **existing**, and a list underneath
gives who holds its claim and the last message the overseer sent it. A thread the
overseer only read is left out. Click a box to open its thread.

The record comes from the overseer's own tool calls, so it holds only what was
done while its thread was open in Zed. claude-acp does not report a model to
this view yet, and its subagents appear only if it announces them as sessions.

## Follow

**Follow** on the sidebar row (or **agent: follow overseer**) shows whichever
thread the overseer last started, claimed or messaged, and the file and line its
agent is working on. The workflow view has a **Follow** button for each thread
too. The status bar says what is followed. Any key or click stops it.

It uses Zed's own "follow the agent", so it sees only what the agent reports.
claude-acp reports a file and line for reads and edits, a file alone for some
writes, and nothing for commands. An edit made by a shell command is invisible.

## Limits

- The check runs for as long as the thread is loaded. Zed keeps an idle
  overseer loaded, but quitting Zed or closing its window ends the check. The
  thread keeps its history, so send the `/loop` message again.
- No program can list, read, claim or message the overseer's thread through
  thread control, so the overseer cannot act on itself. Other programs cannot
  see it either.
