@issue-301
Feature: Claude plan usage over thread control
  `get_usage` returns the 5-hour and weekly limits of the Claude plan and the
  cost of each open thread, so an overseer can see how much is left.

  Scenario: Usage has no limits until an agent reports them
    Given no agent has reported plan limits since Zed started
    When get_usage is asked
    Then the limits are null and no thread has a cost

  Scenario: Usage gives the limits and the cost of allowed threads
    Given an agent reported its 5-hour limit and thread control is limited to "/work"
    When get_usage is asked and threads inside and outside "/work" have a cost
    Then the limit is returned and only the threads inside are listed, dearest first

  Scenario: The sidebar popover draws a bar under each limit
    Given an agent reported that 85% of the 5-hour limit is used
    When the "Claude usage" popover is opened
    Then the line reads "85% (High)" and the bar under it is in the warning colour
