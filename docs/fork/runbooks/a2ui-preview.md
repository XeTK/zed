# A2UI preview runbook

For the file format and the component list, see the [user guide](../a2ui-preview.md).

Start with the error strip. The preview shows it above the surface as "N errors". Expand it
with the arrow. Each line reads `line <number>: <CODE> <message>`. Only the first 50 are listed,
followed by "and N more".

## Error codes

| Code | What it means | Usual cause | Fix |
| --- | --- | --- | --- |
| `PARSE_ERROR` | The line could not be read as a message. | The line is not JSON, or is not an object. Or `version` is missing or not a string, the line does not have exactly one message key besides `version`, or `surfaceId` is missing. Or a component or prop has the wrong type or an unknown value, such as `"justify": "middle"`. | Fix the named line. Check the prop spelling and value in the [component table](../a2ui-preview.md#components). |
| `UNSUPPORTED_VERSION` | The line's `version` is not `"1.0"`. | The agent wrote an older or newer version, or a number instead of the string. | Set `"version":"1.0"` on every line. |
| `UNSUPPORTED_MESSAGE` | The message key is not one of the four the preview handles. | Something like `callRendererFunction` or `createSurfaceV2`. | Delete that line. The preview handles only `createSurface`, `updateComponents`, `updateDataModel` and `deleteSurface`. |
| `INTEGRITY_ERROR` | The message does not fit the surfaces that already exist. | `createSurface` for a `surfaceId` that exists. Or `updateComponents`, `updateDataModel` or `deleteSurface` for a surface that was never created or was already deleted. Or a component that contains itself. | Send `createSurface` first, or use a new `surfaceId`. Remove the duplicate `createSurface` or `deleteSurface`. Check that a component does not list its own `id` in its children. |
| `UNKNOWN_COMPONENT` | A component name is not registered. The pane shows `<Name> (not supported yet)` in its place. In a `.oui` file it shows `Unknown component <Name>`, with the components that call held under it. | A typo such as `Stats`, or a component not in the table, such as `Video`. | Use a name from the component table. |
| `EXPRESSION_ERROR` | A binding or function call could not be evaluated, or a prop expected a list, text or number and got something else. | `updateDataModel` path that does not start with `/`, such as `a/b`. An unknown `@call` name. A function given a wrong argument. A `@path` that is not text. `openUrl`, which always fails. | Use a JSON Pointer that starts with `/`. Check the function name and arguments against the [function table](../a2ui-preview.md#values-bindings-and-functions). |

A missing child is not an error. If a component lists an `id` that no component has yet,
the pane shows `Waiting for component "<id>"` in its place, and the agent may still be
streaming. If that stays after the file is complete, the child's `id` is misspelled.

## Logs

Zed writes the preview's messages to its normal log. There are two ways to read it.

- **Open Log.** In the command palette, run **Open Log** (`zed::OpenLog`). It opens the last
  1000 lines of the log in a buffer.
- **The log file.** On macOS it is `~/Library/Logs/Zed/Zed.log`. The previous session is in
  `Zed.log.old`. These paths come from `crates/paths/src/paths.rs`.

Logs are written to the file unless Zed's standard output is a terminal. In that case they go to
the terminal (`crates/zed/src/main.rs`).

The default level is `info`, so the `warn` lines below always appear. The `debug` lines need a filter.

### Log targets

The target is the Rust module path. The crate is `a2ui_preview`.

| Target | Level | Message | When |
| --- | --- | --- | --- |
| `a2ui_preview::preview_view` | `debug` | `a2ui: reparsed in <time>: <N> components, <M> errors` | After each reparse of the file. `N = 0` means nothing in the file was parsed as a component. |
| `a2ui_preview::preview_view` | `warn` | `a2ui: <CODE> first seen: <message>` | The first time each error code appears in a preview tab. Later errors with the same code are not logged again for that tab. |
| `a2ui_preview::components::icon` | `debug` | `a2ui: no icon for "<name>", showing a circle` | An `Icon` or `icon` prop names an icon the table does not know. |
| `a2ui_preview::catalog` | `warn` | `a2ui: component <Name> registered twice, keeping the last one` | A bug in the crate, not in the file. |
| `a2ui_preview::charts::paint` | `warn` | `could not build a chart path: <error>` | A chart could not be drawn. The chart is left out. |

### Turning on debug logs

Zed reads the filter from the `ZED_LOG` environment variable, or from `RUST_LOG` if `ZED_LOG` is not set
(`crates/zlog/src/zlog.rs`). The filter is a comma-separated list of `module=level`. For this
crate, use:

```sh
ZED_LOG=a2ui_preview=debug
```

Zed reads the variable at startup, so set it before Zed starts, then restart Zed. Apps opened
from Finder or the Dock do not inherit variables from your shell. The usual macOS way to set one
for them is `launchctl setenv ZED_LOG a2ui_preview=debug`, then restart Zed. This route was not
tested for this document. Remove the variable afterwards with `launchctl unsetenv ZED_LOG`.

## The pane is blank

Work down the list. Stop at the first step that explains it.

1. **Is the file named `*.a2ui.jsonl`?** Look at the tab name. A file called `report.jsonl` or
   `report.a2ui.json` does not qualify, and **Open Preview** does nothing for it. Rename the file.
2. **Is the file empty, or is the pane saying "Waiting for root component…"?** Then no surface has
   a component with `"id":"root"`. Search the file for `"id":"root"`. If it is missing, add it to the
   `components` of an `updateComponents` line, or to the `createSurface` line.
3. **Is there an error strip?** Expand it. Fix the first line it names, then check the rest. A
   `createSurface` line that failed never created its surface, so each later line for that
   surface fails with `INTEGRITY_ERROR`.
4. **Does every line say `"version":"1.0"`?** A line with another version is skipped with
   `UNSUPPORTED_VERSION`.
5. **Is the file saved?** The preview reparses 100 ms after an edit, a save, or a reload from disk.
   If the disk copy has changed and the pane still shows the old content, close the preview tab
   and run **Open Preview** again.
6. **Is the root a container with children?** A `root` that lists no `children` shows nothing.
   Check that each `id` in its `children` matches a component `id` in the file, character for character.
7. **Still blank?** Turn on debug logs (above) and open the log. Find the
   `a2ui: reparsed in ...` line for this file. If `N components` is `0`, the file's
   component lines did not parse. Look for the `PARSE_ERROR` warnings in the same log.
   If `N` is above `0` but the pane is still blank, the problem is in a component's props.
   Compare them with the [component table](../a2ui-preview.md#components).
