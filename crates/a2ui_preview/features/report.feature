Feature: Report components
  Stat shows a figure a report is built from.

  Scenario: A stat reads its label, value, delta and trend
    Given a stat with a label, a value, a delta and an up trend
    When the stat is parsed
    Then the stat keeps each of those fields

  Scenario: A stat with a tone outside the catalog is reported
    Given a stat whose tone is "bad"
    When the stat is parsed
    Then a "PARSE_ERROR" is reported for the tone

  Scenario: Stats render without errors
    Given a stat and a second stat with an icon
    When they are rendered
    Then no error is reported
