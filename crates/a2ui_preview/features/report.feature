Feature: Report components
  Stat and StatGroup show the figures a report is built from.

  Scenario: A stat reads its label, value, delta and trend
    Given a stat with a label, a value, a delta and an up trend
    When the stat is parsed
    Then the stat keeps each of those fields

  Scenario: A stat with a tone outside the catalog is reported
    Given a stat whose tone is "bad"
    When the stat is parsed
    Then a "PARSE_ERROR" is reported for the tone

  Scenario: A stat group has one entry per item
    Given a stat group with two items
    When the group is parsed
    Then the group has two stats in the order listed

  Scenario: A stat group item reads its value from the data model
    Given a stat group whose item value is a binding to the data model
    When the group is parsed
    Then the item shows the bound value

  Scenario: Stats render without errors
    Given a stat group and a stat
    When they are rendered
    Then no error is reported

  Scenario: A key value list reads its column count and hints
    Given a key value list with two columns and an item with a hint
    When the list is parsed
    Then the list keeps the column count and the hint

  Scenario: Key value rows render without errors
    Given a key value list with a title and one item
    When it is rendered
    Then no error is reported

  Scenario: An empty state needs a title
    Given an empty state with only a description
    When it is parsed
    Then a "PARSE_ERROR" is reported for the title

  Scenario: A skeleton has as many lines as asked
    Given a skeleton with two lines and a skeleton with zero lines
    When they are parsed
    Then the first has two lines and the second is reported

  Scenario: Empty states and skeletons render without errors
    Given one of each component
    When they are rendered
    Then no error is reported

  Scenario: A code block shows its code under an optional filename
    Given a code block with a filename and a code block without a code
    When they are parsed
    Then the first keeps its filename and code, and the second is reported

  Scenario: A code blocks copy button copies the exact code
    Given a code block with indentation, blank lines and a line that wraps
    When its copy button is clicked, or reached with the keyboard and pressed
    Then the clipboard holds exactly the code

  Scenario: A timeline entry needs a title
    Given a timeline with an entry that has no title
    When it is parsed
    Then a "PARSE_ERROR" is reported for the title

  Scenario: Code blocks and timelines render without errors
    Given a code block and a timeline with one entry
    When they are rendered
    Then no error is reported

  Scenario: A progress bar takes a value from 0 to 100
    Given a progress bar with a value of 98.6 and one with a value of 101
    When they are parsed
    Then the first keeps its value and the second is reported

  Scenario: A radial progress takes a tone
    Given a radial progress with a warning tone
    When it is parsed
    Then the tone is warning

  Scenario: Progress bars render without errors
    Given a progress bar and a radial progress
    When they are rendered
    Then no error is reported

  Scenario: A callout takes its severity from its tone
    Given a callout with a warning tone and a callout with no tone
    When they are parsed
    Then the first has the warning severity and the second has info

  Scenario: An alert needs a title and a known tone
    Given an alert with no title and an alert with a tone outside the catalog
    When they are parsed
    Then each one reports its problem

  Scenario: Callouts and alerts render without errors
    Given a callout and an alert
    When they are rendered
    Then no error is reported

  Scenario: An accordion needs items with titles
    Given an accordion with an item that has no title
    When it is parsed
    Then a "PARSE_ERROR" is reported for the title

  Scenario: An accordion opens one item unless it allows several
    Given an accordion with three items
    When items are opened and closed
    Then only one item is open unless the accordion allows several

  Scenario: A section needs a title
    Given a section with a description and no title
    When it is parsed
    Then a "PARSE_ERROR" is reported for the title

  Scenario: Accordion state survives a re-parse with the same ID
    Given an open item in an accordion
    When the surface is parsed again with the same accordion ID
    Then the item is still open

  Scenario: Accordion state resets for a new ID
    Given an open item in an accordion
    When the accordion has a new ID
    Then no item is open

  Scenario: Accordions and sections render without errors
    Given an accordion and a section with a child
    When they are rendered
    Then no error is reported

  Scenario: A callout is padded and edged in its tone colour
    Given a callout with a tone
    When it is rendered
    Then it has 12 pixels of padding, a 3 pixel left edge and a faint background in the tone's status colour
    And its title is semibold

  Scenario: The weather report fits a narrow pane
    Given the weather report fixture
    When it is laid out 300 pixels wide
    Then it reports no errors
    And its stats share equal columns and wrap onto a second row
    And its charts draw and its gauge stays inside the pane
