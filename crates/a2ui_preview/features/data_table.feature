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
