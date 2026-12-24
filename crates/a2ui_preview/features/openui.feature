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

  Scenario: A Stack can be the root of an oui file
    Given a file whose root is a Stack of a title, nested Stacks, a Card and a chart
    When the report is evaluated
    Then no errors are listed
    And the root is a Stack with its children, direction and gap

  Scenario: Stack arguments are positional in the official order
    Given a Stack written with children, direction, gap, align, justify and wrap
    When the report is evaluated
    Then each argument becomes the prop of that name

  Scenario: A Stack with only children leaves every other prop unset
    Given a Stack written with only children
    When the report is evaluated
    Then direction, gap, align, justify and wrap are not set, and the renderer's defaults apply

  Scenario: An invalid Stack value is dropped and reported
    Given a Stack with a direction, gap and justify outside the official values
    When the report is evaluated
    Then each is reported as a type-mismatch and left out, and the Stack still renders
    And a Stack with no children is reported as missing-required

  Scenario: A Stack report that is still being written renders at every length
    Given the Stack report cut off after every character
    When each prefix is evaluated
    Then any prefix that has a root has a Stack as its root

  Scenario: A Stack report renders without errors
    Given the Stack report with every component registered
    When it is rendered
    Then no error is reported

  Scenario: An inline header is a heading with the official argument names
    Given an InlineHeader with a heading and a description
    When it is rendered
    Then it renders as a Heading with that text and subtitle
