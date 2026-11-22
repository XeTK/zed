Feature: Layout containers
  Column, Row, Card, Spacer and Divider arrange the components they contain.

  Scenario: A column renders its children in order
    Given a column with three text children
    When the surface is rendered
    Then the children are rendered in the order they are listed

  Scenario: An invalid justify value is reported and the children still render
    Given a row whose justify is not a known value
    When the surface is rendered
    Then a "PARSE_ERROR" is reported
    And the row's children are still rendered

  Scenario: A divider is vertical when its axis is vertical
    Given a divider whose axis is "vertical"
    When the divider's props are read
    Then its axis is vertical
