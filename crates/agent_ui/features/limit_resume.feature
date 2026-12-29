Feature: Resuming a thread after its Claude usage limit resets
  A ticked thread that stopped on a limit carries on once the limit resets,
  without losing anything that was queued for it.

  @issue-331
  Scenario: A queued message is sent as the resume
    Given a message was queued during a turn that hit the limit
    When the resume fires
    Then the queued message is sent and no other message is added
    And unsent text and keyboard focus are left alone

  @issue-331
  Scenario: Queued messages go in order
    Given two messages were queued during a turn that hit the limit
    When the resume fires and that turn ends
    Then the second message is sent after the first

  @issue-331
  Scenario: A queued message that hits the limit again is not sent twice
    Given two queued messages and a resume that sent the first
    When that turn hits the limit again
    Then the second waits for the new reset and is the only one sent then

  @issue-331
  Scenario: A queued message that cannot be sent asks for you
    Given a queued message the agent cannot take
    When the resume fires
    Then the message stays queued and the thread says it needs you

  @issue-331
  Scenario: A queued message being edited is waited for
    Given the cursor is in the queued message
    When the resume fires
    Then nothing is sent until the cursor leaves it

  @issue-331
  Scenario: A busy thread is tried again without using up an attempt
    Given a waiting resume whose thread is busy
    When the resume fires
    Then it shows when it will try again, and sends once the thread is free

  @issue-331
  Scenario: A busy thread does not hold up the others
    Given two threads waiting to resume and the first is busy
    When the limit resets
    Then the second resumes without waiting for the first
