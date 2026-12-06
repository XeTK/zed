Feature: Showing a multi-agent workflow as a graph
  "Show Workflow Graph" opens the workflow the active thread belongs to in the
  A2UI preview pane. It refreshes while the tab is open, and clicking a node
  opens that thread.

  Scenario: The graph shows every thread with its parent and status
    Given a workflow with a running root, a child waiting for approval and a failed subagent
    When the workflow surface is built
    Then each node has its parent, its agent and model (or "subagent") and the graph's status name

  Scenario: Clicking a subagent opens its parent thread
    Given a subagent node under thread "c"
    When the workflow surface is built
    Then the subagent's open_thread action opens "c"

  Scenario: Show Workflow Graph opens one live tab per workflow
    Given a thread open in the agent panel
    When "Show Workflow Graph" runs twice
    Then there is one graph tab, and renaming the thread updates it within a few seconds
