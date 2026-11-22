Feature: Fallbacks and layout polish

  Scenario: An unsafe video URL renders a card without a link
    Given a Video whose url is a file path
    When the preview renders it
    Then it shows a card with no link and reports no error

  Scenario: Unsupported components render fallbacks without errors
    Given a surface with every fallback and interactive component
    When the preview renders it
    Then no component reports UNKNOWN_COMPONENT

  Scenario: Tabs and modals render their children
    Given a Tabs and a Modal with children
    When the preview renders them
    Then the first tab and the modal content are shown
