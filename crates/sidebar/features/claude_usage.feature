Feature: Claude plan usage at the foot of the sidebar

  Scenario: The sidebar popover draws a bar under each limit
    Given an agent reported that 85% of the 5-hour limit is used
    When the "Claude usage" popover is opened
    Then the line reads "85% (High)" and has a bar at 85 beside it
