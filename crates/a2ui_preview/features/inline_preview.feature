Feature: Showing a report from inline content
  An agent can hand Zed the text of a report instead of writing a file into the
  project. The text opens as a preview tab named by the agent, and is lost when
  the tab or Zed closes.

  Scenario: Inline content opens as a preview tab
    Given a project open with a file in the editor pane
    When a report's text is shown with the title "Weekly"
    Then a preview tab named "Weekly" opens in the editor pane
    And no new pane is split off
    And the preview is the active tab

  Scenario: Showing the same title again updates its tab
    Given a preview tab named "Weekly" is open
    When other text is shown with the title "Weekly"
    Then the tab shows the new text
    And no second tab is opened

  Scenario: A different title opens a second tab in the same pane
    Given a preview tab named "Weekly" is open
    When a report's text is shown with the title "Daily"
    Then both tabs are in the same pane

  Scenario: A closed inline tab opens again
    Given a preview tab named "Weekly" was closed
    When a report's text is shown with the title "Weekly"
    Then a new tab named "Weekly" opens

  Scenario: Content over the size limit is refused
    Given a project open with a file in the editor pane
    When more than 2 MiB of text is shown
    Then it is refused and no tab opens

  Scenario: A blank title is refused
    Given a project open with a file in the editor pane
    When a report's text is shown with a blank title
    Then it is refused and no tab opens
