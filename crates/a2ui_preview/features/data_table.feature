Feature: DataTable
  A DataTable shows rows with a search, sortable columns and pages.

  Scenario: Search matches any cell without case
    Given a table with rows whose cells hold names and numbers
    When the search is "ALPHA" or "10"
    Then only the rows with a matching cell are shown

  Scenario: A new search goes back to the first page
    Given a table on its second page
    When a new search is typed
    Then the table shows the first page of the results

  Scenario: Sorting toggles between ascending and descending
    Given a table sorted ascending by a column
    When the same header is clicked again
    Then the column is sorted descending

  Scenario: Mixed types in one column sort numbers first
    Given a column with numbers and text
    When the column is sorted ascending
    Then the numbers come in numeric order before the text

  Scenario: Paging stops at the first and last page
    Given a table with three pages
    When previous is clicked on the first page and next is clicked past the last
    Then the page never goes below 1 or above 3

  Scenario: An empty result has one empty page
    Given a table whose search matches no rows
    When the table is shown
    Then it has no rows and one page

  Scenario: A table renders without errors
    Given a data table with a title, columns of each format and three rows
    When it is rendered
    Then no error is reported

  Scenario: Cells show their column format
    Given a number, a currency, a percent, a compact number, a date and a badge
    When each is shown in its column
    Then each shows its format, and a date that is not ISO 8601 is reported

  Scenario: The footer shows the row count and the page
    Given a table with ten matching rows and three pages on its second page
    When the footer is shown
    Then it reads "10 rows · page 2 of 3"

  Scenario: Typing in the search box filters the rows
    Given a table with a search box and the rows "Alpha" and "beta"
    When "ALP" is typed into the search box
    Then the table keeps only the row that matches

  Scenario: A table too wide for its pane scrolls sideways
    Given a table with six columns
    When it is laid out 300 pixels wide
    Then its columns keep 80 pixels each and the table scrolls sideways
    And at 800 pixels wide the columns share the whole width
