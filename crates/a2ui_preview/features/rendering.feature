Feature: Rendering a surface
  Components are looked up in the catalog by type name and rendered from the
  "root" component down.

  Scenario: A known component tree renders without errors
    Given a surface whose components are all in the catalog
    When the surface is rendered
    Then no errors are reported

  Scenario: An unknown component renders a placeholder
    Given a surface with a component type that is not in the catalog
    When the surface is rendered
    Then a placeholder is shown in its place
    And an "UNKNOWN_COMPONENT" error is reported

  Scenario: A child that has not arrived yet is not an error
    Given a component whose child has not been sent yet
    When the surface is rendered
    Then a waiting placeholder is shown and no error is reported

  Scenario: A component that contains itself is reported
    Given a component that is its own descendant
    When the surface is rendered
    Then an "INTEGRITY_ERROR" is reported and rendering stops at the cycle

  Scenario: The flake report fixture renders
    Given the flake report fixture from the spike
    When it is rendered with a catalog that only knows "Column" and "Text"
    Then every other component shows as a placeholder
    And the only errors are "UNKNOWN_COMPONENT"
