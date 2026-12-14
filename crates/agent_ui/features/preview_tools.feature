Feature: Showing an A2UI report over thread control
  A program connected through `zed --mcp` can show a report in Zed without
  writing it into a project: `show_a2ui_preview` takes the report's text, and
  `open_a2ui_preview` accepts a file in Zed's scratch folder.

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

  Scenario: A report in the scratch folder opens though no project holds it
    Given thread control is on with read and write access
    When open_a2ui_preview is called with a report in the scratch folder
    Then a preview tab opens as the active tab
    When it is called again with the same report
    Then the same tab is reused
    And with a project limit that excludes every open project it finds no project

  Scenario: Only the scratch folder itself is exempt from the project check
    Given thread control is on with read and write access
    When open_a2ui_preview is called with a report in a folder next to the scratch folder
    Then it is refused as not inside a project
    When it is called with a link in the scratch folder that points outside it
    Then it is refused as not inside a project

  Scenario: OpenUI reports open like A2UI reports
    Given thread control is on with read and write access
    When open_a2ui_preview is called with a .oui report in the project
    And it is called with a .oui report in the scratch folder
    And show_a2ui_preview is called with OpenUI text
    Then each opens a preview tab

  Scenario: An agent can ask for the OpenUI components
    Given thread control is on
    When get_openui_prompt is called
    Then it returns the OpenUI rules and one signature line per component
