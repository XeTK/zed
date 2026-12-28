Feature: Controls in the message box's toolbar

  Scenario: Resume and schedule are one menu in the toolbar
    Given a Claude thread with nothing waiting
    Then no row is shown above the message box
    And the toolbar's resume menu holds the resume tick and "Schedule…"

  Scenario: A waiting resume is visible without opening the menu
    Given a Claude thread stopped on a limit with resume ticked
    Then "Resumes at" with its Cancel button is shown above the message box

  Scenario: Thread permissions are changed from the toolbar
    Given thread control is not "read_write"
    When the thread permissions menu is opened
    Then it says the permissions apply to every thread and are not in effect
    When create is set to "Allow" and archive to "Deny"
    Then only those two settings change in the settings file
