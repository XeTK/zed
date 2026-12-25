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

  Scenario: A stack is a column with a medium gap unless it says otherwise
    Given a Stack without props
    When its props are read
    Then it is a column with a 12 pixel gap, starting at the start and stretching across

  Scenario: A stack reads direction, gap, align, justify and wrap
    Given a Stack for each official value of those props
    When its props are read
    Then each value is read, with gap names in pixels from none to 2xl

  Scenario: A wrapping stack treats between as start
    Given a Stack with wrap on and justify "between"
    When its props are read
    Then it packs children at the start, while evenly stays evenly and a stack without wrap keeps between

  Scenario: A stack rejects the words of column and row
    Given a Stack given "col", "spaceBetween" or a numeric gap
    When its props are read
    Then each is a PARSE_ERROR, and a wrap that is not true or false is an EXPRESSION_ERROR

  Scenario: A column stack puts its gap between its children
    Given a Stack with three children, and one with gap "2xl"
    When the surface is laid out
    Then the first leaves 12 pixels and the second 36 pixels

  Scenario: A row stack shares its width like a row
    Given a Stack with direction "row" and three children and gap "none"
    When the surface is laid out
    Then the children are the same width
    And a Stack with the default gap leaves 12 pixels between neighbours

  Scenario: A row stack keeps text at its own width beside a card
    Given a Stack with direction "row" of an icon and a card
    When the surface is laid out 400 pixels wide
    Then the icon keeps its own width and the card takes the rest

  Scenario: A wrapping row stack wraps children at their own width
    Given a Stack with direction "row", wrap on and three 60 pixel children in 150 pixels
    When the surface is laid out
    Then the children keep 60 pixels and the third wraps onto a new line

  Scenario: A row stack that sets justify keeps its children at their own width
    Given a Stack with direction "row" and justify "between"
    When the surface is laid out
    Then its children keep their own width and the last one ends at the right edge

  Scenario: An invalid stack value is reported and the children still render
    Given a Stack whose gap is not a known name
    When the surface is rendered
    Then a "PARSE_ERROR" is reported
    And the stack's children are still rendered

  Scenario: A wrapping row stack gives a chart a width to draw in
    Given a Stack with direction "row" and wrap on, holding two cards that each hold a chart
    When the surface is laid out 600 pixels wide
    Then each card's cell is 300 pixels wide on one line, and no chart says it is too narrow
