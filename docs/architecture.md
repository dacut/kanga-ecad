# Architecture

This is the plan for serving kanga-ecad through a web UI: what runs where, how editing and storage
work, and the order things get built in. The `kanga-kicad-*` crates exist today. Everything else
named here is planned unless [Order of work](#order-of-work) says it is done.

## Goals

- Display schematics, symbols, footprints, and boards.
- Edit them, with several people in the same project at once.
- Load and save them in different places: a server's local disk, S3 or similar object storage, or
  the user's own machine.
- Export them to other formats and other storage locations.
- Work offline for extended periods in a desktop application.

A deployment can offer only some of these. A PCB house, for example, might only display designs.

## Overview

The **server** holds the design. It loads, parses, edits, saves, and exports. The **browser** draws
what the server sends and handles the pointer and keyboard. The desktop application is the same
server and the same UI in one [Tauri](https://tauri.app) process.

```
Browser or Tauri webview: TypeScript UI, WebGL2 drawing
        │
        │  open project, get scene, send command, receive changes, save, export
        │
Server, or the same code inside Tauri
        ├─ Live documents: one per open project, shared by everyone in it
        ├─ kanga-kicad-* crates: parse, resolve, annotate, connect, write
        └─ Storage: local disk or S3
```

| Server | Browser |
|---|---|
| Load, parse, save, export | Draw, pan, zoom, show and hide layers |
| Apply commands, undo, work out nets | Hover, select, snap to the grid |
| Produce scenes and changes to them | Preview drags and wires being drawn |

Nothing that follows the pointer waits for the network. While something is dragged, the browser
moves its drawing; on release it sends one command, such as "move these items by this much".

### Why the server holds the design

- Large boards are heavy. In a test on one Mac, KiCad's `jetson-agx-thor-baseboard` demo (an 85 MB
  board) parsed in 1.2 s natively. In WebAssembly it took 6.2 s and about 1 GB of memory.
- One authoritative copy makes collaboration, validation, and saving much simpler.
- View-only sites do not have to send the KiCad files. The geometry is still visible, so this is
  not copy protection.

The cost is a server with state. Open projects live in memory, so they need eviction when idle,
recovery after a crash, and, with more than one server process, routing to the process that has
them. A server that opens files from strangers also needs limits on size, memory, and time. There is
none on time yet, and a project can be made to take much longer to load than others of its size.
Before a server is open to strangers, it should load projects in a process that it can stop.

All crates but the server still build for WebAssembly, and CI checks it. That keeps open the option
of running commands in the browser too, if waiting for the server ever feels slow.

## Crates

Core crates do no waiting: no async runtime, no network, and no UI. They also take times and new
UUIDs from their caller, so that the same input always gives the same result.

| Crate | Purpose |
|---|---|
| `kanga-scene` | A drawing as shapes on layers, with the ID of the item each belongs to, what differs between two drawings, and a compact, versioned transfer format for both |
| `kanga-stroke-font` | KiCad's text shapes and measurements |
| `kanga-kicad-scene-*` | Scenes from symbols, schematics, footprints, and boards |
| `kanga-image-header` | The size and resolution of images, without decoding them |
| `kanga-scene-svg` | SVG from scenes, for export and for tests without a browser |
| `kanga-kicad-edit` | Commands, how they apply, and undo |
| `kanga-live` | Projects as viewers see them, drawn, with numbered revisions and the changes between them |
| `kanga-storage` | The async storage interface, with local disk (`kanga-storage-disk`) and S3 in crates of their own |
| `kanga-protocol` | What the server and its viewers send each other, with examples that both sides are tested with |
| `kanga-server` | HTTP and live updates, sessions, sign-in hook, and permissions |
| `web/` | The TypeScript UI, including an embeddable viewer |

KiCad's `newstroke_font.cpp` is under the GPL and this repository is under the MIT license, so that
file must not be copied or translated. The sources it is made from are under other licenses:

- The Newstroke font, with kana and full-width forms, is under CC0. `kanga-stroke-font` has its own
  program that generates our glyphs from these sources.
- Chinese ideographs come from a font under the SIL Open Font License, which does not allow
  changing them to the MIT license. For now they are drawn as boxes of the right width. A separate
  crate under that license can add them later.

## Collaboration

Editing is built for several people from the first command, because undo, saving, and reconnecting
are hard to change later. Features people see, such as a list of who is here, can come later.

**One live document.** Everyone in a project shares one document on the server. The server applies
commands one at a time and numbers each resulting revision. Clients never change the document
themselves; they send commands and receive changes.

**Commands state intent.** A command names items by UUID and says what to do: "move these by this
much", not "replace this sheet". It also carries the revision its sender had seen and an ID, so that
sending it again after a dropped connection does not apply it twice.

| What two people do | Result |
|---|---|
| Change different properties of an item | Both changes stay |
| Change the same property | The later command wins |
| Change an item someone just deleted | Rejected, with the reason |

**Undo is per person.** Undo is a new command that reverses that person's last one. It never goes
back to a snapshot, which would undo other people's work. If someone has since changed the same
thing, undo says so and leaves it alone.

**Annotation is a command.** Symbols are placed unannotated (`R?`), as in KiCad, so placing them at
the same time cannot conflict. Annotating is a single command that the server applies to the current
revision.

**Commands are logged.** The log restores unsaved work after a crash and lets a client that
reconnects catch up from the last revision it saw.

**Derived data comes from the server.** Nets, junctions, and wire cleanup are worked out after a
command is applied, so everyone gets the same answer.

The server orders commands, so this does not use CRDTs (data structures that merge without a
server). They would allow merging long offline edits, but a merge can satisfy a CRDT and still be a
wrong circuit.

Valid commands can also combine badly: two edits can short two nets together. The server can report
that nets changed, but people have to decide what is right.

### Pointers, highlights, and comments

- **Your own pointer** stays in the browser.
- **Live highlights and selections** are optional. They are sent to others but are not commands, and
  they are not logged or saved.
- **Comments and markup** are saved in a file of our own beside the project, never in KiCad's files.
  Each is attached to an item's UUID and a position. If the item is deleted, the comment is kept and
  shown as detached.

## Storage

Saving writes KiCad files for one revision of the document. It names the stored revision it started
from. If the stored files have changed since, saving reports a conflict and overwrites nothing.

**Local disk.** A project stays an ordinary KiCad directory that KiCad can open. Each file is
replaced atomically, but a crash can leave a save of several files half done. If KiCad or another
program changes the files, the document is reloaded when it has no unsaved changes; otherwise the
user is asked.

**S3.** Files are stored by content hash. A manifest lists the files of each revision, and a pointer
to the current manifest is replaced with a conditional write. This makes saving several files atomic
and keeps history. The objects are not a browsable KiCad directory; `.kpz` packages are for import
and export.

**Export.** Formats such as `.kpz`, BOM, netlist, and SVG are produced on the server. So are copies
to other storage locations, which keeps their credentials out of the browser.

## Permissions

Each session has some of `view`, `edit`, `save`, and `export`. The server checks them on every
request, and the UI hides what is not allowed. A view-only site can also publish scenes as static
files and run no server.

## Desktop and offline use

The Tauri application must be fully usable offline for hours at a time. It runs the server code in
its own process with projects on the local disk. So:

- The UI, fonts, and everything else it needs are part of the application, not fetched.
- Opening, editing, saving, and exporting local projects never needs a network or a sign-in.
- Libraries are read from the local disk.
- The command log is on the local disk, so a crash offline loses no work.

This covers projects stored locally. Taking a project from a shared server offline works through a
local copy, which can be saved back if nobody has changed the project in the meantime. If someone
has, saving reports a conflict, and merging is manual.

The page reaches the server through a port that only this computer can reach, since Tauri's
protocols for pages of its own have no WebSockets. Other programs and users of the computer can
reach it too, so the application needs a secret that only its page has.

Electron is not supported. A trial, `crates/kanga-desktop`, shows that WebKitGTK, the webview Tauri
uses on Linux, can draw schematics with WebGL2, follow changes, and be used with the mouse. CI
checks that on Ubuntu by the colors on the screen. A sheet with 20,000 wires took about 40 ms per
frame there, without a graphics processor. The trial says nothing about real graphics hardware:
Tauri [reports](https://tauri.app/develop/debug/linux-graphics/) blank or flickering windows, mostly
with NVIDIA, which has to be tried on such computers before a release. If that cannot be solved,
Electron can run the server as a separate process instead.

## Choices made

- **TypeScript for the UI.** Panels, text entry, accessibility, and embedding are easier there. What
  a design means stays in Rust.
- **WebGL2, not WebGPU.** WebGPU is reported to be missing from WebKitGTK, which Tauri uses on
  Linux. WebGL2 works there.
- **Schematics are edited before boards.** Interactive routing and design rule checks are projects of
  their own.
- **One server process at first.** It has every open project. Routing between processes waits until
  it is needed.

## Order of work

1. **Core preparation.** *Done:* `ProjectLoader`, which loads a project without doing the reading;
   file access by bytes, with kinds of errors and removal; lenient board reading, which keeps items
   it cannot read; and a WebAssembly build in CI.
2. **Scenes.** *Done:* the transfer format, the font, symbols, and schematics, with the colors,
   widths, and dashes of net classes, and SVG output compared with `kicad-cli`'s. The frame around
   the page is still missing.
3. **Viewer.** A read-only server on local disk and the web viewer. The protocol has revision numbers
   and live changes from the start. *Done:* the server, which has no sign-in yet and so only listens
   on its own computer unless told otherwise, the web viewer, and a trial of Tauri on Linux.
4. **Footprints and boards** in the viewer.
5. **Editing.** Commands, the log, undo, saving, and conflicts, for schematics: moving, properties,
   and wires first, then placing symbols from libraries. Tests run several simulated clients with
   interleaved commands, undo, and dropped connections, and check that all end with the same
   document.
6. **S3.**
7. **Tauri application,** with the page built in, a secret for its server, and tests with no network
   and on real graphics hardware.
8. **Later:** who is here, shared highlights, comments, board editing, and more than one server
   process.
