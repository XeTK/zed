Feature: Dynamic values and bindings
  A property can be a literal, a data-model binding or a function call.
  Bindings read the surface's data model; function calls take resolved arguments.

  Scenario: A binding to an absolute path reads the model
    Given a data model with a "title" of "Hi"
    When a binding to "/title" is resolved as a string
    Then the result is "Hi"

  Scenario: A relative path in a list item reads that item
    Given a list template rendering item 1 of "/guests"
    When a binding to "name" is resolved
    Then the result is the "name" of "/guests/1"

  Scenario: A missing path is null, not an error
    Given a data model without "/missing"
    When a binding to "/missing" is resolved
    Then the result is null and no error is reported

  Scenario: Index gives the template position
    Given a list template rendering item 1
    When "@index" is resolved
    Then the result is 1

  Scenario: A nested call is evaluated inside out
    Given a call to "not" whose argument is a call to "not" with true
    When the outer call is resolved
    Then the result is true

  Scenario: An unknown function is an expression error
    Given a call to a function name that does not exist
    When the call is resolved
    Then an "EXPRESSION_ERROR" is reported

  Scenario: Logic functions combine booleans
    Given the values true and false
    When "and", "or" and "not" are called on them
    Then the results are false, true and true

  Scenario: Validation functions return a validation result
    Given a required value, an email, a number, a pattern and a length limit
    When each validation function is called
    Then each returns a validation result with "valid" set to true or false

  Scenario: Format string expands paths
    Given a data model with "name" set to "Ada" and "n" set to 3
    When "formatString" is called with "Hi ${/name}, you have ${/n} items."
    Then the result is "Hi Ada, you have 3 items."

  Scenario: A list template renders one child per item
    Given a column whose children are a list template over "/guests"
    When the surface is rendered
    Then each item's child reads its own relative paths

  Scenario: A missing list renders nothing
    Given a list template over a path that is not in the model
    When the surface is rendered
    Then no children are rendered and no error is reported

  Scenario: Numbers and currency format deterministically
    Given the number 1234.5
    When it is formatted with grouping, and as USD currency
    Then the results are "1,234.5" and "$1,234.50"

  Scenario: Dates format from ISO 8601
    Given the ISO 8601 date "2026-11-22T09:30:00+01:00"
    When it is formatted with "E MMM d, yyyy h:mm a"
    Then the result is "Sun Nov 22, 2026 9:30 AM"

  Scenario: Pluralize picks a form
    Given a count of 0, 1 or 2 with singular, plural and zero forms
    When "pluralize" is called
    Then the zero, singular and plural forms are chosen in turn

  Scenario: Opening a URL needs user activation
    Given a call to "openUrl"
    When the call is resolved
    Then an "EXPRESSION_ERROR" with "requires user activation" is reported
