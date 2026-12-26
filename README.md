# kanga-ecad
KiCad compatible libraries and frameworks in Rust

## Trying the viewer

`kanga-server` serves the KiCad projects in a directory, and a web page that shows their schematics
and follows changes to their files. It only reads them. Building the page needs
[Node.js](https://nodejs.org) 24 or newer.

```sh
(cd web && npm ci && npm run build)
cargo run --release -p kanga-server -- --web web/dist path/to/projects
```

Then open <http://127.0.0.1:8017>. Drag to move the sheet, and turn the wheel to zoom.

It has no sign-in yet, so by default only the computer it runs on can reach it. See `--help` for
other options.

`kanga-desktop` is a trial of the same in a window of its own:

```sh
cargo run --release -p kanga-desktop -- web/dist path/to/projects
```

On Linux it needs the development files of WebKitGTK (`libwebkit2gtk-4.1-dev` on Debian and Ubuntu).
Without them, leave it out of builds of everything with `--workspace --exclude kanga-desktop`.

[docs/architecture.md](docs/architecture.md) has the plan, and
[the protocol](crates/kanga-protocol/src/lib.rs) is for other viewers. [web/](web/README.md) is the
page.
