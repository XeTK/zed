Feature: Heatmap and Gauge
  Heatmap shades each cell of a grid by its value, from the background towards the error colour.
  Gauge shows one value on a semicircle, between a minimum and a maximum.

  Scenario: Cells take their columns and rows in order of first appearance
    Given cells whose x and y labels repeat, and one repeated cell
    When the cells are grouped
    Then the columns and rows keep their first-appearance order, and the last value of a repeated cell is kept

  Scenario: A zero or negative value is not shaded
    Given cells with a value of zero and with a negative value
    When the cells are shaded
    Then neither is shaded, and negative values do not count towards the largest value

  Scenario: A heatmap with every value zero or a single cell does not divide by zero
    Given a heatmap whose only value is zero, and one with a single cell
    When the cells are shaded
    Then no shade is divided by zero, and the single cell is fully shaded

  Scenario: A heatmap cell is shaded in proportion to its share of the largest value
    Given cells valued 1 and 4
    When the cells are shaded
    Then the cell valued 1 is a quarter shaded and the cell valued 4 is fully shaded
