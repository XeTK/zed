Feature: Reading a multi-agent workflow over thread control
  `get_workflow` returns the tree of threads a thread belongs to, so a
  program outside Zed can follow a whole multi-agent run.

  Scenario: The whole workflow is returned from any thread in it
    Given thread "root" started "first" and "second", and "first" started "grandchild"
    When get_workflow is asked about "grandchild"
    Then the root is "root" and all four threads are listed with their parents

  Scenario: A thread whose parent is gone is the root
    Given thread "child" whose recorded parent no longer exists
    When get_workflow is asked about "child"
    Then "child" is the root and the only node

  Scenario: list_threads shows each thread's parent
    Given thread "parent" started "child"
    When the threads are listed
    Then "child" has parent_thread_id "parent" and "parent" has none

  Scenario: An external agent's subagents show in its workflow
    Given an open thread whose agent announced a subagent session labelled "Find the tests"
    When the workflow is read
    Then the subagent is a node under that thread with the label "Find the tests" and its session's status
