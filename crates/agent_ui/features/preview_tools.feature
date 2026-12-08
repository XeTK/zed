Feature: Showing an A2UI report over thread control
  A program connected through `zed --mcp` can show a report in Zed with
  `show_a2ui_preview`, handing over the report's text instead of a file.

  Scenario: Showing a report opens a tab and showing it again updates it
    Given thread control is on with read and write access
    When show_a2ui_preview is called with the title "Weekly"
    Then a preview tab opens as the active tab
    When it is called again with the title " Weekly "
    Then the same tab is reused
    And a call without content is refused

  Scenario: Showing a report follows the open_preview permission and the project limit
    Given thread control is read only
    Then show_a2ui_preview is not allowed
    Given thread control is limited to a project that is not open
    Then show_a2ui_preview finds no project to use
    Given the open_preview permission is "ask"
    When the person denies the prompt
    Then no preview tab opens
