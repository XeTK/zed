Feature: Documentation
  The user guide and runbook describe what the preview renders and how to fix it.

  Scenario: The user guide documents every registered component
    Given the components the catalog registers
    When the component table in the user guide is read
    Then every registered component has a row in the table
