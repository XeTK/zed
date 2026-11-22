Feature: Chart core
  Charts map data onto axes, format numbers and pick colours. Every position they compute is
  finite, even for data with no spread.

  Scenario: Axis ticks are round numbers inside the data
    Given values from -3 to 7
    When the axis asks for five ticks
    Then the ticks are -2, 0, 2, 4 and 6

  Scenario: A chart with one value still maps to a finite position
    Given a single value of 7.5
    When the value is mapped onto a range of 0 to 100
    Then the position is the middle of the range

  Scenario: Values are formatted as numbers, currency, percent or compact
    Given the values 1234.5 and 3400000
    When each is formatted as a number, as USD, as a percent or as compact text
    Then the number is "1,234.5", the currency is "$1,234.50", the compact text is "3.4M"

  Scenario: Series keep the order they first appear
    Given points for series "b", then "a", then "b" again
    When the points are grouped
    Then the series are listed as "b" and "a", and "b" keeps its two points

  Scenario: Series colours come from the theme and wrap around
    Given the active theme's player colours
    When a colour is chosen for each series index
    Then the colours are the theme's player colours in order, and the list repeats

  Scenario: A smooth line does not overshoot between its points
    Given points that rise, peak and fall
    When the points are joined with a monotone cubic
    Then no control point lies outside the range of the two points it joins

  Scenario: A series with fewer than two points draws no line
    Given a series with one point
    When its line and area are built
    Then no path is built

  Scenario: The hovered point is the nearest one within reach
    Given two points at the origin and at (100, 0)
    When the cursor is 3 pixels from the second point
    Then the second point is hovered, and a cursor 50 pixels away hovers nothing

  Scenario: Axis labels are formatted round numbers
    Given values from -3 to 7
    When the axis labels are formatted as numbers
    Then the labels are -2, 0, 2, 4 and 6

  Scenario: The legend lists series in first-appearance order
    Given points for series "b", then "a", then "b" again
    When the chart's legend is built
    Then the legend lists "b" and then "a"

  Scenario: Hovering a point selects it for the tooltip
    Given a chart with two points in one series
    When the cursor moves onto the second point
    Then the second point is the hovered point

  Scenario: A chart with no data still draws its frame
    Given a chart with no points
    When the chart is drawn
    Then it draws its axes and has no hovered point

  Scenario: Chart marks paint into a canvas
    Given a background, a line, a smooth line, an area and a ring
    When the canvas is drawn in a test window
    Then the drawing completes without an error
