/**
 * Runs the server and looks at its page in a browser. Needs `npm run build`, the server's program,
 * whose path is in `KANGA_SERVER` if it is not where Cargo puts it, and a browser from Playwright,
 * whose name can be in `KANGA_BROWSER`.
 */

import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, afterEach, before, beforeEach, test } from "node:test";
import { type Browser, type Page, chromium, webkit } from "playwright";

const web = join(import.meta.dirname, "../..");
const program = process.env["KANGA_SERVER"] ?? join(web, "../target/debug/kanga-server");
const kind = process.env["KANGA_BROWSER"] === "webkit" ? webkit : chromium;

/** The page is A4. */
const [WIDTH, HEIGHT] = [297, 210];
const PAGE = [250, 250, 247];
const RED = [255, 0, 0];
const BLUE = [0, 0, 255];

/** A blue pixel, stretched over 20 mm. */
const IMAGE = `(image (at 50 150) (scale 236.2) (uuid "00000000-0000-0000-0000-000000000003")
  (data "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC"))`;

const child = `(sheet (at 200 100) (size 30 20) (stroke (width 0) (type solid)) (fill (color 0 0 0 0))
  (uuid "00000000-0000-0000-0000-000000000009")
  (property "Sheetname" "Child <b>" (at 200 99 0) (effects (font (size 1.27 1.27))))
  (property "Sheetfile" "child.kicad_sch" (at 200 121 0) (effects (font (size 1.27 1.27))))
  (instances (project "demo" (path "/00000000-0000-0000-0000-000000000001" (page "2")))))`;

/** A schematic with a thick red wire across the page at a height in millimeters. */
function schematic(id: number, y: number, more = ""): string {
  return `(kicad_sch (version 20250114) (generator "test")
    (uuid "00000000-0000-0000-0000-00000000000${id}") (paper "A4") (lib_symbols)
    (wire (pts (xy 20 ${y}) (xy 180 ${y})) (stroke (width 4) (type solid) (color 255 0 0 1))
      (uuid "00000000-0000-0000-0000-000000000002")) ${more})`;
}

let directory: string;
let server: ChildProcess;
let address: string;
let browser: Browser;
let page: Page;
let errors: string[];
let screenshots: number;

function write(file: string, contents: string) {
  writeFileSync(join(directory, "demo", file), contents);
}

/** Starts the server, on the same port as before if there was one. */
async function serve() {
  const listen = address ? new URL(address).host : "127.0.0.1:0";
  server = spawn(program, ["--listen", listen, "--web", join(web, "dist"), directory], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  address = await new Promise<string>((resolve, reject) => {
    server.stdout!.once("data", (line) => {
      const url = /http:\S+/.exec(String(line))?.[0];
      if (url) resolve(url);
      else reject(new Error(`the server said ${line}`));
    });
    server.once("error", reject);
    server.once("exit", (code) => reject(new Error(`the server ended with ${code}`)));
  });
}

async function stop() {
  const ended = new Promise((resolve) => server.once("exit", resolve));
  server.kill();
  await ended;
}

before(async () => {
  directory = mkdtempSync(join(tmpdir(), "kanga-web-"));
  mkdirSync(join(directory, "demo"));
  await serve();
  browser = await kind.launch();
});

after(async () => {
  await browser?.close();
  // One that was killed has no exit code.
  if (server && server.exitCode === null && server.signalCode === null) await stop();
  rmSync(directory, { force: true, recursive: true });
});

beforeEach(async () => {
  write("demo.kicad_pro", "{}");
  write("demo.kicad_sch", schematic(1, 50, child + IMAGE));
  write("child.kicad_sch", schematic(4, 80));
  page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  errors = [];
  screenshots = 0;
  page.on("pageerror", (error) => errors.push(String(error)));
  // Refusals of the content policy are only told here.
  page.on("console", (message) => {
    if (message.type() === "error" && !message.text().includes("ERR_CONNECTION")) {
      errors.push(message.text());
    }
  });
});

afterEach(async () => {
  await page.close();
});

async function open() {
  await page.goto(`${address}/?project=demo/demo.kicad_pro`);
  await page.locator(".message").waitFor({ state: "hidden" });
}

/** Checks that nothing went wrong in the page. */
function expectNoErrors() {
  // In WebKit, Playwright adds an empty style for each screenshot, which the content policy refuses.
  let expected = kind === webkit ? screenshots : 0;
  const isExpected = (error: string) =>
    error.startsWith("Refused to apply a stylesheet") && expected-- > 0;
  assert.deepEqual(
    errors.filter((error) => !isExpected(error)),
    [],
  );
}

/** The color of the drawing at a place in millimeters, when all of the page is shown. */
async function colorAt(x: number, y: number): Promise<number[]> {
  const drawing = page.locator(".drawing");
  const box = (await drawing.boundingBox())!;
  const scale = Math.min(box.width / WIDTH, box.height / HEIGHT) * 0.95;
  const place = [
    box.width / 2 + (x - WIDTH / 2) * scale,
    box.height / 2 + (y - HEIGHT / 2) * scale,
  ];
  screenshots++;
  const image = (await drawing.screenshot()).toString("base64");
  // The page itself is not allowed to load this.
  const reader = await browser.newPage();
  const color = await reader.evaluate(
    async ([image, x, y]) => {
      const loaded = new Image();
      loaded.src = `data:image/png;base64,${image}`;
      await loaded.decode();
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [loaded.width, loaded.height];
      const context = canvas.getContext("2d")!;
      context.drawImage(loaded, 0, 0);
      return [...context.getImageData(x, y, 1, 1).data.slice(0, 3)];
    },
    [image, place[0]!, place[1]!] as const,
  );
  await reader.close();
  return color;
}

function isNear(color: number[], expected: number[]): boolean {
  // Browsers may convert colors for the screen.
  return color.every((part, index) => Math.abs(part - expected[index]!) <= 12);
}

/** Waits for a color, as drawings change a little later than the page. */
async function expectColor(x: number, y: number, expected: number[]) {
  let color: number[] = [];
  for (let tries = 0; tries < 40; tries++) {
    color = await colorAt(x, y);
    if (isNear(color, expected)) return;
    await page.waitForTimeout(100);
  }
  assert.fail(`${color} at ${x}, ${y} is not ${expected}`);
}

test("sheets are drawn, and change when their files do", async () => {
  await page.goto(address);
  await page.getByRole("link", { name: "demo" }).click();
  await page.locator(".message").waitFor({ state: "hidden" });
  await expectColor(100, 50, RED);
  await expectColor(100, 80, PAGE);
  await expectColor(50, 150, BLUE);
  await page.locator(".connection.live").waitFor();

  write("demo.kicad_sch", schematic(1, 80, child));
  await expectColor(100, 80, RED);
  await expectColor(100, 50, PAGE);

  // A broken file leaves the drawing as it was, and says so.
  write("demo.kicad_pro", "{");
  await page.getByText("could not be loaded").waitFor();
  await expectColor(100, 80, RED);
  write("demo.kicad_pro", "{}");
  await page.getByText("could not be loaded").waitFor({ state: "hidden" });
  expectNoErrors();
});

test("sheets are chosen, and layers hidden", async () => {
  await open();
  await page.getByRole("link", { name: "Child <b>" }).click();
  await expectColor(100, 80, RED);
  await expectColor(100, 50, PAGE);
  assert.match(await page.title(), /^Child <b> – demo/);

  await page.goBack();
  await expectColor(100, 50, RED);
  await page.goForward();
  await expectColor(100, 80, RED);
  // The address leads to the same sheet.
  await page.reload();
  await expectColor(100, 80, RED);

  const wires = page.getByRole("checkbox", { name: "Wire" });
  await wires.uncheck();
  await expectColor(100, 80, PAGE);
  await wires.check();
  await expectColor(100, 80, RED);
  expectNoErrors();
});

test("changes do not hide that a sheet does not exist", async () => {
  await open();
  await page.locator(".connection.live").waitFor();
  await page.evaluate(() => {
    history.pushState(null, "", `${location.search}&sheet=none`);
    dispatchEvent(new PopStateEvent("popstate"));
  });
  const message = page.getByText("This sheet is not in the project.");
  await message.waitFor();

  write("demo.kicad_sch", schematic(1, 80, child.replace("Child <b>", "Renamed")));
  await page.getByText("Renamed").waitFor();
  // The drawing changes at about the same time as the list.
  await page.waitForTimeout(500);
  assert.ok(await message.isVisible());
  await page.goBack();
  await message.waitFor({ state: "hidden" });
  await expectColor(100, 80, RED);
  expectNoErrors();
});

/** A scene with a thick red line, as the server would send it. The points are in 0.1 µm. */
function lineScene(from: readonly [number, number], to: readonly [number, number]): Buffer {
  const number = (value: number) => {
    const bytes = [];
    for (; value >= 128; value = Math.floor(value / 128)) bytes.push((value % 128) + 128);
    return [...bytes, value];
  };
  const distance = (value: number) => number(((value << 1) ^ (value >> 31)) >>> 0);
  const layers = [1, 4, ...Buffer.from("Wire"), 255, 0, 0, 255];
  const item = [...Array<number>(16).fill(1), 0];
  const shape = [8, 0, ...number(40_000), 2, ...from.flatMap(distance)];
  shape.push(...to.flatMap((value, axis) => distance((value - from[axis]!) | 0)));
  const head = [...Buffer.from("KSCN"), 3, ...number(10_000)];
  return Buffer.from([...head, ...layers, 0, 1, ...item, 1, ...shape]);
}

test("lines can start at the end of all coordinates", async () => {
  // Files cannot have such coordinates, but the format can.
  await page.route("**/api/scene?*", async (route) => {
    const body = lineScene([-(2 ** 31), 1_200_000], [600_000, 1_200_000]);
    await route.fulfill({ response: await route.fetch(), body });
  });
  await open();
  await expectColor(30, 120, RED);
  await expectColor(100, 120, PAGE);
  expectNoErrors();
});

test("the drawing is moved and zoomed", async () => {
  await open();
  await expectColor(100, 50, RED);
  const box = (await page.locator(".drawing").boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  const scale = Math.min(box.width / WIDTH, box.height / HEIGHT) * 0.95;

  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + 30 * scale, { steps: 3 });
  await page.mouse.up();
  await expectColor(100, 80, RED);

  await page.getByRole("button", { name: "Show all of the sheet" }).click();
  await expectColor(100, 50, RED);

  // The wire is 55 mm above the middle, and so 27.5 mm once it is half as large.
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, Math.log(2) / 0.002);
  await expectColor(140, 105 - 27.5, RED);
  await page.locator("canvas").press("Home");
  await expectColor(100, 50, RED);
  expectNoErrors();
});

test("the page connects again after the server was away", async () => {
  await open();
  await page.locator(".connection.live").waitFor();
  await stop();
  await page.getByText("The connection to the server was lost.").waitFor();
  await expectColor(100, 50, RED);

  write("demo.kicad_sch", schematic(1, 80));
  await serve();
  await page.locator(".connection.live").waitFor();
  await expectColor(100, 80, RED);
  await page.getByText("Child <b>").waitFor({ state: "hidden" });
  expectNoErrors();
});

test("problems are shown", async () => {
  await page.goto(`${address}/?project=demo/none.kicad_pro`);
  await page.getByText("Trying again.").waitFor();
  await page.goto(`${address}/?project=demo/demo.kicad_pro&sheet=none`);
  await page.getByText("This sheet is not in the project.").waitFor();

  write("demo.kicad_sch", schematic(1, 50, child.replace("child.kicad_sch", "none.kicad_sch")));
  await page.getByText("1 problem").click();
  await page.getByText("none.kicad_sch").first().waitFor();
});
