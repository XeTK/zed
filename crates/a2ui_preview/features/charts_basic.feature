Feature: Basic charts
  LineChart, AreaChart and BarChart plot data as lines, filled areas or bars. Sparkline is a
  small line with its value.

  Scenario: A sparkline reads its values, label, value, delta and tone
    Given a sparkline with a label, three values, a value, a delta and a "positive" tone
    When the sparkline is parsed
    Then the sparkline keeps each of those fields

  Scenario: A sparkline needs a list of numbers
    Given a sparkline whose values are text, and one whose values include text
    When each is parsed
    Then each one is reported

  Scenario: A sparkline has no axes or legend
    Given a sparkline with two series
    When its frame is built
    Then no legend is shown

  Scenario: A sparkline with no values shows the empty state
    Given a sparkline with an empty values list
    When it is rendered
    Then no error is reported

  Scenario: Sparklines render without errors
    Given a sparkline with a label, a value and a negative tone
    When it is rendered
    Then no error is reported

  Scenario: A vertical bar chart places one bar per category
    Given a bar chart with two categories and one series
    When the bars are laid out
    Then there is one bar per category, and each category has a label

  Scenario: A horizontal bar chart puts categories on its vertical axis
    Given a bar chart with "horizontal" set to true
    When the chart is parsed
    Then its bars are horizontal

  Scenario: Grouped bars sit side by side and stacked bars sit on each other
    Given a category with two series
    When the bars are laid out grouped and then stacked
    Then grouped bars share the category without overlapping, and stacked bars touch

  Scenario: Bars start at zero
    Given a bar chart with one positive value
    When the bar is laid out
    Then the bar ends at the zero line

  Scenario: Bar categories can be text or numbers
    Given points whose categories are the text "docs" and the number 2024
    When the categories are grouped
    Then the labels are "docs" and "2024"

  Scenario: A bar chart with no data shows the empty state
    Given a bar chart with an empty data list
    When it is rendered
    Then no error is reported and the empty state is shown

  Scenario: Bar charts render without errors
    Given a vertical bar chart and a stacked horizontal bar chart
    When they are rendered
    Then no error is reported

  Scenario: A line chart reads its title, data and curve
    Given a line chart with a title, one point and "curve" set to true
    When the chart is parsed
    Then the chart keeps its title and data, and its line is smooth

  Scenario: A line chart is straight unless it asks for a curve
    Given a line chart with no "curve" prop
    When the chart is parsed
    Then its line is straight

  Scenario: A line chart with one series shows no legend
    Given a line chart whose points all belong to one series
    When the chart's frame is built
    Then no legend is shown

  Scenario: A line chart with several series shows a legend
    Given a line chart whose points belong to two series
    When the chart's frame is built
    Then a legend is shown

  Scenario: An area chart reads whether it is stacked
    Given an area chart with "stacked" set to true
    When the chart is parsed
    Then the chart is an area that is stacked and its line is straight

  Scenario: Line and area charts space text x values evenly
    Given a line chart and an area chart whose x values are days of the week
    When they are laid out
    Then the days are evenly spaced in first-seen order, each labelled on the axis

  Scenario: A line chart thins out text labels that do not fit
    Given a line chart with seven day names in a narrow pane
    When it is painted
    Then the first label is shown and some of the others are left out

  Scenario: A chart whose data is not a list is reported
    Given a line chart whose data is text
    When the chart is parsed
    Then a "PARSE_ERROR" is reported

  Scenario: A chart with no data shows the empty state
    Given a line chart with an empty data list
    When it is rendered
    Then no error is reported and the empty state is shown

  Scenario: Line and area charts render without errors
    Given a smoothed line chart and a stacked area chart
    When they are rendered
    Then no error is reported

  Scenario: A chart too narrow to draw shows a note
    Given a bar chart with three bars
    When it is laid out with less than one pixel of plot per bar
    Then it shows "Too narrow to draw" instead of its axes
    And with one pixel per bar it draws the chart

  Scenario: A bar chart draws seven bars in 120 pixels
    Given a bar chart with seven categories
    When it is 120 pixels wide
    Then it draws seven bars, each at least one pixel wide

  Scenario: A bar chart thins out labels that do not fit
    Given a bar chart with seven day names and 96 pixels of plot
    When the labels are chosen
    Then the first label is shown and some of the others are left out
    And with room for every label, all seven are shown
