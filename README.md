# Amber

Amber is a mountable versioning filesystem written in [Rattle](https://github.com/anthropics/rattle).

It wraps any existing directory and transparently versions writes, renames, and deletes into a content-addressed store. Read-only history is exposed under `.amber/`.

- [Project specification](docs/amber.md)
- [Agent contribution guide](AGENTS.md)

Licensed under the [Apache License 2.0](LICENSE).
