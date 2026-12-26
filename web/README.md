# Web viewer

The page that `kanga-server` serves: a list of projects, and a viewer that follows their changes.

| File                           | What it does                                                            |
| ------------------------------ | ----------------------------------------------------------------------- |
| `src/app.ts`                   | The page                                                                |
| `src/viewer.ts`                | Shows a drawing in an element of any page, to look around in            |
| `src/client.ts`                | Follows a project on the server, and connects again when that is needed |
| `src/protocol.ts`              | What the server sends, as `crates/kanga-protocol` has it                |
| `src/scene.ts`                 | Drawings and their transfer format, as `crates/kanga-scene` has them    |
| `src/drawing.ts`, `src/arc.ts` | Turns drawings into lines and triangles                                 |
| `src/renderer.ts`              | Draws those with WebGL2                                                 |

What a design means is up to the server. This only draws what it gets.

## Working on it

```sh
npm ci
npm run check         # Types and formatting; `npm run format` formats
npm test              # Without a browser
npm run build         # Into dist
npm run test:browser  # With a browser and the server; see test/browser/viewer.test.ts
npm run test:desktop  # With the desktop application, on Linux; see test/desktop/desktop.test.ts
```

The browser tests need `cargo build -p kanga-server`, `npm run build`, and
`npx playwright install chromium-headless-shell`.

Tests of the formats read the same example files as the tests in Rust, so the two cannot drift apart.

## Limits

- Lines that are partly transparent are darker where they bend, since each straight part is drawn on
  its own.
- Areas whose outline crosses itself may be filled differently than in KiCad.
- Images are left out once those of a sheet have 67 million pixels together.
- Very large drawings have less detail: after four million lines and triangles, dashed lines are
  solid, and arcs have few corners.
