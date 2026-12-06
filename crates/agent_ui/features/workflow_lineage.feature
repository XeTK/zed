Feature: Recording which thread started which
  When an agent uses the `create_thread` tool, the new thread remembers the
  thread that started it. A thread with no recorded parent is the root of a
  workflow.

  Scenario: A thread remembers the thread that started it
    Given thread "A" started thread "B" and "B" started "C"
    Then the parent of "B" is "A" and the parent of "C" is "B"
    And "A" has no parent and its only child is "B"

  Scenario: Lineage survives a restart
    Given thread "A" started thread "B"
    When Zed restarts
    Then the parent of "B" is still "A"

  Scenario: create_thread records the calling thread as the parent
    Given a thread "A" in the sidebar
    When "A" creates a thread through the sibling-thread host
    Then the new thread's parent is "A"
