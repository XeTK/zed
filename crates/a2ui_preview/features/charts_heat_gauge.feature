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

  Scenario: A gauge below all its thresholds keeps the accent colour
    Given a gauge whose value is below its lowest threshold
    When the threshold tone is picked
    Then no tone is picked, so the fill keeps the accent colour

  Scenario: A gauge between thresholds takes the tone of the highest one it has reached
    Given a gauge with warning at 6 and error at 10, and a value of 8
    When the threshold tone is picked
    Then the tone is warning

  Scenario: A gauge exactly at a threshold takes the tone of that threshold
    Given a gauge with warning at 6 and error at 10, and values of 6 and 10
    When the threshold tone is picked for each value
    Then 6 gives warning and 10 gives error

  Scenario: A gauge above all its thresholds takes the tone of the highest
    Given a gauge with warning at 6 and error at 10, and a value of 11.4
    When the threshold tone is picked
    Then the tone is error

  Scenario: Unsorted thresholds pick the same tone as sorted ones
    Given the thresholds for 10 (error) and 6 (warning), in that order
    When the threshold tone is picked for several values
    Then each value picks the same tone as the sorted thresholds

  Scenario: A gauge reads thresholds as a list or as warning and error numbers
    Given a gauge whose thresholds are a list, and one with warning 6 and error 10
    When each is parsed
    Then both keep the same thresholds

  Scenario: A threshold outside the gauge range keeps its colour
    Given a threshold of 40 on a gauge with a range of 0 to 16
    When the tone is picked for a value of 41, and the tick is placed
    Then the tone is error, and the tick is drawn at the end of the arc

  Scenario: Invalid thresholds are reported and left out
    Given thresholds with a text value, an unknown tone, a non-object item, a non-text tone, and a missing value, and a text warning
    When the gauge is parsed
    Then it still parses, keeps only the valid threshold, and reports six errors

  Scenario: Gauges with thresholds render without errors
    Given gauges with a list of thresholds, with warning and error numbers, and with a threshold outside the range
    When they are rendered
    Then no error is reported

  Scenario: A gauge scales down to fit its cell and stays centred
    Given a gauge
    When it is laid out 80 pixels wide, half its full size
    Then its arc is half its full width and half its full height
    And at 400 pixels wide the arc keeps its full size in the middle
