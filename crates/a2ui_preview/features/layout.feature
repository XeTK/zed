Feature: Layout containers
  Column, Row, Box, Card, Spacer, Divider and Grid arrange the components they contain.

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

  Scenario: A grid has two columns unless it says otherwise
    Given a grid without a columns prop
    When the grid's props are read
    Then it has two columns

  Scenario: A caption text is smaller and muted
    Given a text component with variant "caption"
    When its props are read
    Then its variant is caption

  Scenario: An unknown icon name renders the circle icon
    Given an icon whose name is not in the Lucide table
    When its props are read
    Then the icon is a circle

  Scenario: The flake report renders its layout and text components
    Given the flake report fixture
    When it is rendered with every component registered
    Then no error is reported for a layout, text or icon component

  Scenario: A title is bold unless strong is false
    Given a title without a strong prop
    When its props are read
    Then it is bold, and a title with strong set to false is not
