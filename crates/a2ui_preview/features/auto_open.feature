Feature: Opening the preview of an agent's report by itself
  With the "a2ui_preview.auto_open" setting, a ".a2ui.jsonl" report that an agent
  writes into the project shows its preview without anyone asking for it. The
  preview opens as the active tab of the editor pane, and never splits the window.

  Scenario: Creating a report opens its preview
    Given a project open with auto_open set to "on_create"
    When a "report.a2ui.jsonl" file is created in the project
    Then its preview opens as a tab in the editor pane

  Scenario: Nothing opens when auto-open is off
    Given a project open with auto_open set to "off"
    When a "report.a2ui.jsonl" file is created in the project
    Then no preview tab is opened

  Scenario: Opening a report opens its preview
    Given a project open with auto_open set to "on_open"
    When a "report.a2ui.jsonl" file is opened in an editor
    Then its preview opens as a tab in the editor pane

  Scenario: Reports in a gitignored folder are not opened
    Given a project open with auto_open set to "on_create" and a folder that git ignores
    When a report is created in that folder
    Then no preview tab is opened

  Scenario: A second change does not open a second tab
    Given a report whose preview has auto-opened
    When the report is written again
    Then the project still has one preview tab

  Scenario: A burst of reports opens at most three previews
    Given a project open with auto_open set to "on_create"
    When twenty reports are created at once
    Then three previews are opened and the rest are logged

  Scenario: Auto open shows the preview over the editor tab
    Given a project open with an editor in its pane
    When a "report.a2ui.jsonl" file is created in the project
    Then the preview is the active tab of that pane
    And that pane is still the active pane

  Scenario: A closed preview stays closed until the file is created again
    Given a report whose preview was closed
    When the report is written again
    Then no preview tab is opened
    When the report is deleted and created again
    Then its preview opens as a tab in the editor pane

  Scenario: A preview opened by path shows over the editor tab
    Given a project open with an editor in its pane and a "report.a2ui.jsonl" file
    When another part of Zed opens the report's preview by its path
    Then its preview opens as a tab in the editor pane
    And the preview is the active tab of that pane

  Scenario: Opening a preview by path again reuses its tab
    Given a report whose preview was opened by its path
    When its preview is opened by its path again
    Then the project still has one preview tab
    And the existing tab is reported as reused

  Scenario: A second report opens as a tab beside the first
    Given a report whose preview was opened by its path
    And the preview's pane is the active pane
    When another report's preview is opened by its path
    Then it opens as a tab in the same pane as the first preview
    And no new pane is split off

  Scenario: A preview opens in an empty editor pane
    Given a project open with no files open in the editor pane
    When a report's preview is opened by its path
    Then the preview opens in that pane
    And no new pane is split off

  Scenario: The first preview does not split the editor's pane
    Given a project open with a file open in the editor pane
    When a report's preview is opened by its path for the first time
    Then the preview opens in the editor's own pane
    And no new pane is split off

  Scenario: Changing the setting applies without a restart
    Given a project open with auto_open set to "off"
    When the setting is changed to "on_create" and a report is created
    Then its preview opens as a tab in the editor pane
