# ui/: Tern's UIs

Each directory here is a UI crate, a front end for the core in `../core/`
([ADR-0011](../../../../../docs/decisions/0011-core-and-ui-apart.md)). The rule:

- A UI crate depends on `tern-api` and on no other Tern crate: never on a core crate, never on
  another UI. `core/tern-core/tests/layering.rs` fails the tests otherwise.
- A commit edits `ui/` or `core/`, never both: a change to the API goes first, alone.
- The front end is chosen when the image is built (`TERN_UI`, default `text`, the core's own
  text UI in `core/tern-text-ui`); nothing is loaded or swapped at run time.
