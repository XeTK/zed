Feature: WorkflowGraph
  A fork extension that draws a tree of agent threads: one row per depth, a
  line from each parent to its children, and each node coloured by status.

  Scenario: A workflow graph places each thread one row below its parent
    Given nodes "root", "child" under "root" and "grandchild" under "child"
    Then they sit in rows 0, 1 and 2, joined by two lines

  Scenario: Sibling threads keep the order they are given
    Given three children of one root, listed as "b", "a", "c"
    Then they take columns 0, 1 and 2 in that order

  Scenario: A parent is centred over its children
    Given a root with two children and a second root
    Then the first root sits halfway between its children
    And the second root takes the next free column

  Scenario: A node whose parent is missing is drawn as a root with a warning
    Given a node whose "parentId" names no node, and a node that is its own parent
    Then both are drawn as roots
    And the preview reports one warning for each

  Scenario: A parent cycle is broken with a warning instead of hanging
    Given "a" under "b" and "b" under "a"
    Then "a" is drawn as a root with "b" under it
    And the preview reports the cycle

  Scenario: Siblings that do not fit wrap onto more rows
    Given a root with more children than fit across the pane
    Then the children sit on several rows
    And no node overlaps another and no line runs through a node

  Scenario: Nodes widen when there is room
    Given a small graph in a wide pane
    Then its nodes are wider than usual, up to a maximum

  Scenario: Resizing the pane lays the graph out again
    Given a graph whose children fit on one row
    When the pane is made narrow and then wide again
    Then the children wrap and then return to one row

  Scenario: Unknown statuses look idle
    Given nodes with the statuses running, needs_approval, done, failed, paused and none
    Then the last two are idle

  Scenario: A node keeps its action for the pane to handle
    Given a node with an "action"
    Then the parsed node holds that action as written

  Scenario: Workflow nodes can be bound to the data model
    Given "nodes" is {"@path": "/workflow/nodes"}
    Then the nodes are read from the data model

  Scenario: The workflow fixture renders children below their parent
    Given "fixtures/workflow.a2ui.jsonl", a graph bound to the data model
    When it is rendered in a pane narrower than the graph
    Then it reports no errors
    And each child is drawn below its parent, and an only child straight below it

  Scenario: Clicking a node sends its action to the handler
    Given a pane with an action handler showing a node whose action is "open_thread"
    When the node is clicked
    Then the handler receives "open_thread" with the node's context

  Scenario: A long label takes a second line and grows its row
    Given a node whose label is wider than any node
    Then its label takes two lines and every box at its depth is taller

  Scenario: A message lights every line down to its thread
    Given a node with a "threadId" two levels down
    When that thread is sent a message
    Then both lines from the top to its box are lit
    And a root or an unknown id lights nothing

  Scenario: A lit line goes dark after four seconds
    Given a lit line
    Then it is still lit after three seconds and dark after four

  Scenario: Messages close together light both lines
    Given two threads sent messages two seconds apart
    Then both lines are lit until the first expires

  Scenario: A second message keeps the line lit
    Given a lit line, with and without reduced motion
    When the thread is sent another message
    Then the line stays lit for four seconds more
