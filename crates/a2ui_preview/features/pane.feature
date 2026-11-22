Feature: Previewing an A2UI file
  The preview tab shows the surfaces of an open ".a2ui.jsonl" buffer and
  re-renders when the buffer changes. Other files are not previewed.

  Scenario: Opening the preview shows the surfaces
    Given an open "minimal.a2ui.jsonl" buffer
    When the preview is opened
    Then the preview has one surface with a root component

  Scenario: Editing the file updates the preview after a pause
    Given the preview of an open A2UI file
    When the buffer is edited
    Then the preview is updated once the edits have been quiet for 100 ms

  Scenario: The preview ignores files that are not A2UI files
    Given an open "notes.md" buffer
    When the preview is opened
    Then no preview tab is opened

  Scenario: Rendering each fixture does not panic
    Given each fixture in the fixtures directory
    When each fixture is rendered
    Then no panic occurs

  Scenario: Errors are listed in a collapsible strip
    Given the errors fixture is previewed
    When the preview is rendered
    Then the strip lists each error with its line number and starts collapsed
