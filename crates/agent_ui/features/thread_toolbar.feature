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
    When "Archive: Allow" is picked in the thread permissions menu with the keyboard
    Then only that setting changes in the settings file
