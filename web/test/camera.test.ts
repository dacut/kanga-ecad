import assert from "node:assert/strict";
import { test } from "node:test";
import { Camera } from "../src/camera.ts";

const UNITS_PER_MM = 10_000;

function camera(): Camera {
  return Object.assign(new Camera(), { width: 800, height: 600 });
}

function assertNear(actual: readonly number[], expected: readonly number[]) {
  for (const [index, value] of actual.entries()) {
    assert.ok(Math.abs(value - expected[index]!) < 1e-3, `${actual} is not near ${expected}`);
  }
}

test("a sheet fits the window", () => {
  const shown = camera();
  shown.fit({ left: 0, top: 0, right: 2_970_000, bottom: 2_100_000 }, UNITS_PER_MM);
  assertNear(shown.toDrawing(400, 300), [1_485_000, 1_050_000]);
  const [left, top] = shown.toDrawing(0, 0);
  const [right, bottom] = shown.toDrawing(800, 600);
  assert.ok(left < 0 && top < 0 && right > 2_970_000 && bottom > 2_100_000);

  // A single point has no size.
  shown.fit({ left: 5, top: 6, right: 5, bottom: 6 }, UNITS_PER_MM);
  assertNear(shown.toDrawing(400, 300), [5, 6]);
  assert.ok(Number.isFinite(shown.scale));
});

test("zooming keeps what is under the pointer", () => {
  const shown = camera();
  shown.fit({ left: 0, top: 0, right: 2_970_000, bottom: 2_100_000 }, UNITS_PER_MM);
  const before = shown.toDrawing(100, 200);
  for (const factor of [2, 1e9, 0.5, 1e-9]) {
    shown.zoom(factor, 100, 200, UNITS_PER_MM);
    assertNear(shown.toDrawing(100, 200), before);
    const pixelsPerMm = shown.scale * UNITS_PER_MM;
    assert.ok(pixelsPerMm < 501 && pixelsPerMm > 0.049);
  }
});

test("the drawing follows the pointer", () => {
  const shown = camera();
  const before = shown.toDrawing(100, 200);
  shown.pan(30, -40);
  assertNear(shown.toDrawing(130, 160), before);
});
