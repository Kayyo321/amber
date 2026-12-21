<p align="center">
  <img src="artwork/TransparentLogo.png" alt="Amber" width="260">
</p>

Amber is a design for a Linux versioning filesystem built with [Rattle](https://github.com/anthropics/rattle). It aims to record selected file changes made through a FUSE mount and expose read-only history under `.amber/`. `amber status` shows that history as a timeline of activity, and changes can be reviewed and undone file by file after a preview. Live files stay in the backing directory; Amber history is not a backup.

- [v1 specification](docs/amber.md)
- [Building and running](docs/building.md)
- [Graphical client](gui/README.md), its [protocol](docs/client-protocol.md) and the [feasibility study](docs/gui.md)
- [Agent contribution guide](AGENTS.md)

Licensed under the [Apache License 2.0](LICENSE).
