@issue-299
Feature: Resuming a closed thread from thread control
  After a restart Zed loads only each window's active project. Taking over or
  sending to a thread in another listed project loads it in the background.

  Scenario: A listed project is loaded in the background
    Given the sidebar lists a project that is not loaded
    When a program takes over one of its threads twice at once
    Then the project is loaded once, the thread resumes, and you are not switched to it

  Scenario: A thread whose folder is gone cannot be resumed
    Given a listed project whose folder has been deleted
    When a program takes over one of its threads
    Then it is told the folder no longer exists

  Scenario: A thread whose project is not open cannot be resumed
    Given a thread whose project Zed does not list
    When a program sends it a message
    Then it is told to open the project in Zed and try again
