# Claude plan usage

Zed keeps the 5-hour and weekly limits of the Claude plan behind the
`claude-acp` agent, and the `get_usage` thread-control tool returns them with the
estimated cost of each open thread. It needs no setting beyond
`agent.thread_control`.

- The numbers appear after a Claude thread has had a reply since Zed started.
  They are not saved, and do not refresh while every thread is idle.
- They are the account's, so they include use on other machines.
- Thread costs are estimates at API list prices, not what the subscription
  charges.
- They come from `_meta["_claude/rateLimit"].unifiedWindows`, which is not a
  documented Claude Code field. If it disappears, `limits` is `null`.
