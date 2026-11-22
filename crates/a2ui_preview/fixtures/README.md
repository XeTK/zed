# Fixtures

Sample `.a2ui.jsonl` files used by the tests. JSONL has no comments, so they
are described here.

- `minimal.a2ui.jsonl`: one `createSurface` with a column, a title and a bound text.
- `flake-report.a2ui.jsonl`: the report from the spike mockup on #72, exported
  from its messages. Uses components from the CopilotKit catalog. Where the
  mockup's `Stat` tones (`good`, `bad`, `neutral`) are not on the CopilotKit page,
  they are the page's names (`positive`, `negative`, `default`) (#78).
- `errors.a2ui.jsonl`: one problem per line. A full surface store (WP1, #74)
  must report, line by line:
  1. valid `createSurface` for `broken`
  2. `PARSE_ERROR` (not JSON)
  3. `UNSUPPORTED_VERSION` (`0.9`)
  4. `INTEGRITY_ERROR` (duplicate `createSurface` for `broken`)
  5. `INTEGRITY_ERROR` (`updateComponents` for a surface that does not exist)
  6. valid, but renders `UNKNOWN_COMPONENT` (`Mystery`) once `root` exists
  7. `UNSUPPORTED_MESSAGE` (`callRendererFunction`)
  8. `INTEGRITY_ERROR` (`deleteSurface` for a surface that does not exist)
