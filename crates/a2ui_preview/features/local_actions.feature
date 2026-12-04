Feature: Actions handled by Zed
  Components with an `action` are clickable only in views that Zed generates and
  that set an action handler (decision 0009). File previews never set one.

  Scenario: Without a handler an action does nothing
    Given a preview with no action handler
    When a component with an action is rendered
    Then it is not clickable and no error is reported

  Scenario: An action without a name is reported
    Given a preview with an action handler
    When a component's action has no name
    Then a PARSE_ERROR is reported and the component is not clickable

  Scenario: Clicking a button sends its action to the handler
    Given a preview with an action handler and a Button whose context is bound to the data model
    When the button is clicked
    Then the handler receives the action's name and its resolved context
