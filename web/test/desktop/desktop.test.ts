/**
 * Runs the trial of the desktop application on Linux, and looks at what is on the screen. That is
 * more than asking the webview for an image, which can be fine even if the window stays empty.
 *
 * Needs `npm run build`; the application, whose path is in `KANGA_DESKTOP` if it is not where Cargo
 * puts it; WebKitGTK's driver, whose path is in `WEBKIT_DRIVER` if it is not in the search path;
 * ImageMagick; and an X server with nothing else on it, such as from `xvfb-run`.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { PAGE, RED, isNear, placeInDrawing, schematic } from "../schematic.ts";
import { Application } from "./webdriver.ts";

const web = join(import.meta.dirname, "../..");
const program = process.env["KANGA_DESKTOP"] ?? join(web, "../target/debug/kanga-desktop");
const driver = process.env["WEBKIT_DRIVER"] ?? "WebKitWebDriver";

let directory: string;
let application: Application;

function write(project: string, file: string, contents: string) {
  mkdirSync(join(directory, project), { recursive: true });
  writeFileSync(join(directory, project, file), contents);
}

/** A schematic with many short wires all over the page. */
function manyWires(count: number): string {
  const wires = Array.from({ length: count }, (_, index) => {
    const [x, y] = [10 + (index % 200) * 1.27, 10 + Math.floor(index / 200) * 1.27];
    const id = String(index).padStart(12, "0");
    return `(wire (pts (xy ${x} ${y}) (xy ${x + 1} ${y + 1})) (stroke (width 0) (type solid))
      (uuid "00000000-0000-0000-0001-${id}"))`;
  });
  return schematic(1, 5, wires.join("\n"));
}

before(async () => {
  directory = mkdtempSync(join(tmpdir(), "kanga-desktop-"));
  write("demo", "demo.kicad_pro", "{}");
  write("demo", "demo.kicad_sch", schematic(1, 50));
  write("large", "large.kicad_pro", "{}");
  write("large", "large.kicad_sch", manyWires(20_000));
  application = await Application.start(driver, 4_445, program, [join(web, "dist"), directory]);
});

after(async () => {
  await application?.stop();
  rmSync(directory, { force: true, recursive: true });
});

/** Waits until something in the page is so. */
async function waitFor(what: string, isSo: () => boolean | Promise<boolean>) {
  for (let tries = 0; tries < 100; tries++) {
    if (await isSo()) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.fail(`${what} did not happen`);
}

const has = (selector: string) =>
  application.run((selector) => document.querySelector(selector) !== null, selector);

/** Where the drawing is in the page, and the page on the screen. */
const layout = () =>
  application.run(() => {
    const { left, top, width, height } = document
      .querySelector(".drawing")!
      .getBoundingClientRect();
    const [screenLeft, screenTop] = [screenX, screenY + outerHeight - innerHeight];
    return { left, top, width, height, screenLeft, screenTop, screenWidth: screen.width };
  });

/** The color on the screen at a place in millimeters, when all of the sheet is shown. */
async function colorAt(x: number, y: number): Promise<number[]> {
  const { left, top, screenLeft, screenTop, screenWidth, ...size } = await layout();
  const place = placeInDrawing(size, x, y);
  const pixels = execFileSync("import", ["-window", "root", "-depth", "8", "rgb:-"], {
    maxBuffer: 1 << 28,
  });
  const [column, row] = [screenLeft + left + place.x, screenTop + top + place.y].map(Math.round);
  const start = (row! * screenWidth + column!) * 3;
  return [...pixels.subarray(start, start + 3)];
}

async function expectColor(x: number, y: number, expected: number[]) {
  let color: number[] = [];
  for (let tries = 0; tries < 50; tries++) {
    color = await colorAt(x, y);
    if (isNear(color, expected)) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.fail(`${color} at ${x}, ${y} is not ${expected}`);
}

test("projects are drawn, moved, and followed", async (t) => {
  const about = await application.run(() => {
    const gl = document.createElement("canvas").getContext("webgl2");
    return [navigator.userAgent, gl?.getParameter(gl.VERSION), gl?.getParameter(gl.RENDERER)];
  });
  t.diagnostic(about.join("; "));

  const link = "a[href*='demo.kicad_pro']";
  await waitFor("the list of projects", () => has(link));
  await application.click(link);
  await waitFor("the connection", () => has(".connection.live"));
  await expectColor(100, 50, RED);
  await expectColor(100, 80, PAGE);

  // Over the WebSocket.
  write("demo", "demo.kicad_sch", schematic(1, 80));
  await expectColor(100, 80, RED);
  await expectColor(100, 50, PAGE);

  const { left, top, ...size } = await layout();
  const [x, y] = [left + size.width / 2, top + size.height / 2];
  await application.drag([x, y], [x, y + 30 * placeInDrawing(size, 0, 0).scale]);
  await expectColor(100, 110, RED);
  await expectColor(100, 80, PAGE);
});

test("large sheets can be moved", async (t) => {
  await application.run(() => {
    location.search = "?project=large/large.kicad_pro";
  });
  await waitFor("the drawing", () => has(".connection.live"));
  await expectColor(100, 5, RED);

  // How fast this is depends on the computer, so it is only told.
  const times = await application.run(async () => {
    const canvas = document.querySelector("canvas")!;
    const { left, top, width, height } = canvas.getBoundingClientRect();
    const middle = { clientX: left + width / 2, clientY: top + height / 2 };
    const frame = () => new Promise<number>((resolve) => requestAnimationFrame(resolve));
    const times = [];
    let last = await frame();
    for (let index = 0; index < 120; index++) {
      const deltaY = index % 40 < 20 ? 20 : -20;
      canvas.dispatchEvent(new WheelEvent("wheel", { ...middle, deltaY, cancelable: true }));
      const now = await frame();
      times.push(now - last);
      last = now;
    }
    return times.sort((a, b) => a - b);
  });
  const [middle, slow] = [times[60]!, times[114]!].map((time) => time.toFixed(1));
  t.diagnostic(`20,000 wires: ${middle} ms per frame, and ${slow} ms for the slowest 5%`);
});
