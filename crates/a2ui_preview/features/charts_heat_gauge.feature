Feature: Heatmap and Gauge
  Heatmap shades each cell of a grid by its value, from the background towards the error colour.
  Gauge shows one value on a semicircle, between a minimum and a maximum.

  Scenario: A heatmap reads its title, subtitle, format and unit
    Given a heatmap with a title, a subtitle, a "percent" format, a unit, and a height
    When the heatmap is parsed
    Then the heatmap keeps each of those fields

  Scenario: A heatmap needs a data list
    Given a heatmap with no data, and one whose data is text
    When each is parsed
    Then each one is reported as a parse error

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

  Scenario: A heatmap with no data shows the empty state
    Given a heatmap with an empty data list
    When it is rendered
    Then no error is reported

  Scenario: Heatmaps render without errors
    Given a heatmap with zero, negative and large values
    When it is rendered
    Then no error is reported

  Scenario: A gauge reads its value, min, max, label and format
    Given a gauge with a title, a value, a min, a max, a label and a "compact" format
    When the gauge is parsed
    Then the gauge keeps each of those fields

  Scenario: A gauge needs a value and a max above its min
    Given gauges with no value, no max, a zero or negative max, and a max equal to its min
    When each is parsed
    Then each one is a parse error

  Scenario: A gauge fills to its value and is clamped to its range
    Given gauges whose value is below, inside and above their range
    When the fill is computed
    Then the fill is 0 below the range, in proportion inside it, and 1 above it

  Scenario: Gauges render without errors
    Given gauges with a value above its max and a value below zero
    When they are rendered
    Then no error is reported
