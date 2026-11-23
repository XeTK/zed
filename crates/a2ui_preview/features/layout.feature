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

  Scenario: Children of a row share its width equally
    Given a row 632 pixels wide with three children and no weights
    When the surface is laid out
    Then the three children are the same width
    And there is a 16 pixel gap between neighbours

  Scenario: A weighted row child takes its share of the width
    Given a row with a child of weight 2 and a child without a weight
    When the surface is laid out
    Then the weighted child is twice as wide as the other

  Scenario: A row that sets justify keeps its children at their own width
    Given a row whose justify is "spaceBetween"
    When the surface is laid out
    Then its children keep their own width and the last one ends at the right edge

  Scenario: A column puts a gap between its children
    Given the surface's root column, and a column inside it
    When the surface is laid out
    Then the root column leaves 20 pixels between its children
    And the inner column leaves 12 pixels

  Scenario: An explicit gap replaces the default gap
    Given a column with gap 2, and a column with disableAutoSpacing
    When the surface is laid out
    Then the first leaves 8 pixels between its children, counting 4 pixel steps
    And the second leaves no gap

  Scenario: An icon beside text keeps its own width
    Given a row of an icon and a text
    When the surface is laid out 400 pixels wide
    Then the icon keeps its own width and the text starts 16 pixels after it

  Scenario: Buttons in a row keep their own width
    Given a row of two buttons in a wide pane
    When the surface is laid out 1200 pixels wide
    Then each button keeps its own width instead of half the row
