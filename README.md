# Amber

Amber is a design for a Linux versioning filesystem built with [Rattle](https://github.com/anthropics/rattle). It aims to record selected file changes made through a FUSE mount and expose read-only history under `.amber/`. Live files stay in the backing directory; Amber history is not a backup.

- [v1 specification](docs/amber.md)
- [Building and running](docs/building.md)
- [Agent contribution guide](AGENTS.md)

Licensed under the [Apache License 2.0](LICENSE).
