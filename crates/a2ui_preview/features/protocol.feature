Feature: Parsing A2UI v1.0 messages
  An agent writes one A2UI message per line of a `.a2ui.jsonl` file.
  The preview parses each line and reports problems with their line numbers
  instead of failing the whole file.

  Scenario: A create surface message is parsed
    Given a line with a valid "createSurface" message
    When the line is parsed
    Then the surface ID, catalog, components and data model are read

  Scenario: A line that is not JSON is a parse error
    Given a line that is not valid JSON
    When the line is parsed
    Then a "PARSE_ERROR" is reported

  Scenario: An unsupported version is rejected
    Given a message with version "0.9"
    When the line is parsed
    Then an "UNSUPPORTED_VERSION" error is reported

  Scenario: A message type this renderer does not handle is reported
    Given a "callRendererFunction" message
    When the line is parsed
    Then an "UNSUPPORTED_MESSAGE" error is reported for that surface

  Scenario: Errors report their line number
    Given a file whose third line is not JSON
    When the file is parsed
    Then the error is reported on line 3
    And blank lines are skipped
