Feature: Seeing every recent workflow at once
  "Show Agents Overview" opens one tab with every workflow that has a thread
  used in the last 24 hours, one graph per project. It refreshes while the
  tab is open, and clicking a node opens that thread.

  Scenario: The overview groups recent workflows by project
    Given "planner" in project "app" started "worker" in project "other", "notes" is in "docs", "old" was last used 2 days ago and "archived" is archived
    When the overview is built
    Then project "app" lists "planner" and "worker", project "docs" lists "notes", and "old" and "archived" are left out

  Scenario: The overview has a heading and a graph per project
    Given workflows in projects "app" and "docs"
    When the overview surface is built
    Then it shows the title "Agents", then a heading and a graph for each project

  Scenario: An empty overview says so
    Given no thread was used in the last 24 hours
    When the overview surface is built
    Then it says there are no agent threads in the last 24 hours

  Scenario: Show Agents Overview opens one live tab
    Given a thread open in the agent panel
    When "Show Agents Overview" runs twice
    Then there is one overview tab, and renaming the thread updates it within a few seconds
