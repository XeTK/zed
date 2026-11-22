Feature: Basic charts
  LineChart and AreaChart plot data as lines or filled areas.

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
