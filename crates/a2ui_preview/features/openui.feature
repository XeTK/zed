Feature: OpenUI Lang reports
  A report can be written in OpenUI Lang instead of A2UI JSONL. The preview
  evaluates it and renders it with the same components, which keep their A2UI
  names and props.

  Scenario: An oui file opens in the preview
    Given a project with a report named "minimal.oui"
    When the preview is opened for it
    Then it shows one surface with a root component
    And no errors are listed

  Scenario: Text without a file is read as OpenUI unless it starts with a brace
    Given report text with no file behind it, as from show_a2ui_preview
    When the text starts with "{"
    Then it is read as A2UI JSONL
    When it starts with a statement such as "root = ..."
    Then it is read as OpenUI Lang

  Scenario: Nested OpenUI components render as A2UI components
    Given a root Column with a named Title, an inline Card and a Tabs item with a child
    When the report is evaluated
    Then each component becomes its own A2UI component
    And slots hold component IDs, with "root" for the root and the statement name for a named component

  Scenario: OpenUI errors are listed like A2UI errors
    Given a report that calls an unknown component and leaves out a required argument
    When the report is evaluated
    Then the preview lists an UNKNOWN_COMPONENT and an INTEGRITY_ERROR
    And each message names the OpenUI error code and the statement

  Scenario: Creating an oui report opens its preview
    Given auto-open is "on_create"
    When a file named "report.oui" is created in the project
    Then its preview opens
    And a file named "report.jsonl" does not open one
