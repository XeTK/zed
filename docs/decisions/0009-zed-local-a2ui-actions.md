---
id: "0009"
title: "Zed handles A2UI actions itself on surfaces it generates"
status: proposed
date: 2026-12-04
deciders: [owner]
consulted: []
supersedes: []
superseded_by: null
tags: [a2ui, agents, fork]
links:
  - https://gitea.xetk.co.uk/xetk-forks/zed/issues/224
  - https://gitea.xetk.co.uk/xetk-forks/zed/issues/157
---

# Zed handles A2UI actions itself on surfaces it generates

## Context

A2UI components such as `Button` carry an `action`: a name and a `context` of bound values. In the A2UI protocol a client sends that action back to the agent that produced the surface. The preview pane (#72) has no way to do that, so every interactive component renders as an inert chip. Issue #157 asked how actions should reach the agent and was closed without a decision.

The workflow graph (#220) needs clicks for a narrower case: Zed itself writes the surface (a graph of agent threads), and a click on a node should open that thread. No agent is involved.

## Decision

The preview view takes an optional action handler. When it is set, components with an `action` become clickable and a click calls the handler with the action's name and resolved context. When it is not set, the preview behaves exactly as before: actions are inert and no errors are reported for them.

Only code that creates the surface itself sets a handler. Previews of `.a2ui.jsonl` files, including files an agent writes, never get one. Sending actions back to an agent stays out of scope; that is the question #157 left open, and it needs its own decision.

## Consequences

- Zed-generated views (the workflow graph first) can be interactive without a transport to the agent.
- File previews are unchanged, so an agent cannot trigger anything in Zed by writing a file.
- The handler is plain Rust, so each caller decides what an action name means. There is no shared action vocabulary yet.
- When #157 is picked up again, an agent transport can be one more handler; the components do not change.
