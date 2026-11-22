Feature: Fallbacks and layout polish

  Scenario: An unsafe video URL renders a card without a link
    Given a Video whose url is a file path
    When the preview renders it
    Then it shows a card with no link and reports no error

