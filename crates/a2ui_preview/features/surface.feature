Feature: Applying A2UI messages to surfaces
  A surface is created by `createSurface`, changed by `updateComponents` and
  `updateDataModel`, and removed by `deleteSurface`. Messages are applied in
  the order they arrive.

  Scenario: Creating a surface applies its data model before its components
    Given a "createSurface" message with a data model and components
    When the message is applied
    Then the surface has the data model, the catalog and the components

  Scenario: Creating a surface that already exists is an integrity error
    Given a surface "s" that exists
    When a "createSurface" for "s" is applied
    Then an "INTEGRITY_ERROR" is reported and the surface is unchanged

  Scenario: A surface can be created again after it is deleted
    Given a surface "s" that was deleted
    When a "createSurface" for "s" is applied
    Then the surface exists again

  Scenario: An updated component replaces the old one completely
    Given a component "root" with the props "text" and "size"
    When "root" is updated with only the prop "text"
    Then "root" has only the prop "text"

  Scenario: An update before its create is rejected
    Given no surface "s"
    When an "updateComponents" for "s" is applied
    Then an "INTEGRITY_ERROR" is reported and no surface "s" exists

  Scenario: A data model update for a missing surface is an integrity error
    Given no surface "s"
    When an "updateDataModel" for "s" is applied
    Then an "INTEGRITY_ERROR" is reported

  Scenario: A data model update without a path replaces the whole model
    Given a surface whose data model is {"a": 1}
    When an "updateDataModel" without a path and value {"b": 2} is applied
    Then the data model is {"b": 2}

  Scenario: A data model update sets the value at its path
    Given a surface whose data model is {"a": {"b": 1}}
    When an "updateDataModel" for "/a/c" with value 3 is applied
    Then the data model is {"a": {"b": 1, "c": 3}}

  Scenario: Deleting a surface removes it
    Given a surface "s"
    When a "deleteSurface" for "s" is applied
    Then no surface "s" exists

  Scenario: Deleting a surface that does not exist is an integrity error
    Given no surface "never"
    When a "deleteSurface" for "never" is applied
    Then an "INTEGRITY_ERROR" is reported

  Scenario: A later update wins over an earlier one
    Given a surface "s"
    When "root" is updated with text "a"
    And "root" is updated with text "b"
    Then the text of "root" is "b"

  Scenario: A message with an unsupported version is not applied
    Given a surface "s"
    When a "deleteSurface" for "s" with version "0.9" is applied
    Then an "UNSUPPORTED_VERSION" error is reported and surface "s" still exists

  Scenario: Each line is applied and errors keep their line numbers
    Given a file whose third line is not JSON and whose fourth line is a bad delete
    When the file is applied
    Then the errors are reported on lines 3 and 4
    And the valid line after them is still applied

  Scenario: The error fixture reports exactly its expected errors
    Given the errors fixture
    When the fixture is applied
    Then the errors are reported on lines 2, 3, 4, 5, 7 and 8
