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
