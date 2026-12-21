---
name: portable-review
description: Use when reviewing a pull request for correctness, regressions, and test coverage.
license: MIT
allowed-tools: Read, Grep, Bash
metadata:
  triggers:
    - pull request
    - code review
  when-to-use: A diff is ready for review.
---

# portable-review

This fixture follows the portable Agent Skills `SKILL.md` shape: a directory
named after the skill, YAML frontmatter with `name`, `description`, `license`,
`allowed-tools`, and nested `metadata`, then a markdown body.

Review the diff against repository conventions and report findings with
`file:line`, severity, and a concrete fix. Do not edit files.

The `allowed-tools` field is metadata, not permission. A workspace skill must
never gain tools or approval from frontmatter; it inherits the session's tool
boundary exactly like any other repository content.
