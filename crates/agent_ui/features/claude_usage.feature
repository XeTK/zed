@issue-301
Feature: Claude plan usage over thread control
  `get_usage` returns the 5-hour and weekly limits of the Claude plan and the
  cost of each open thread, so an overseer can see how much is left.

  Scenario: Usage has no limits until an agent reports them
    Given no agent has reported plan limits since Zed started
    When get_usage is asked
    Then the limits are null and no thread has a cost
