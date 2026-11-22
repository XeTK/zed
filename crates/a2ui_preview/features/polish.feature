Feature: Fallbacks and layout polish

  Scenario: A numeric column header is right-aligned
    Given a DataTable column with align "right"
    When its alignment is read
    Then its header and its cells are placed at the end

  Scenario: A timeline status is shown as a dot
    Given a timeline entry with status "err"
    When its status is read
    Then it is shown in the negative tone, not as text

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

  Scenario: A chart fills the width it is given
    Given a LineChart with two points
    When it is laid out in a window 480 pixels wide and in one 900 pixels wide
    Then its last point moves right with the width

  Scenario: A chart reuses its marks while its bounds do not change
    Given a LineChart that has been painted
    When it is painted again at the same bounds and then at new bounds
    Then only the new bounds rebuild its marks

  Scenario: A bar label fits its category band
    Given a vertical BarChart with four categories
    When each category label is placed
    Then the labels take equal, non-overlapping slots
