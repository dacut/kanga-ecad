import assert from "node:assert/strict";
import { test } from "node:test";
import type { Geometry, Scene } from "../src/scene.ts";
import { shownImages } from "../src/renderer.ts";
import { isSame, sheetArea } from "../src/viewer.ts";

test("only what is new is drawn again", () => {
  const scene: Scene = { unitsPerMm: 10, layers: [], images: [], items: [] };
  const sheet = { scene, size: [297, 210] as const };
  assert.ok(isSame(null, null));
  assert.ok(isSame(sheet, { scene, size: [297, 210] }));
  assert.ok(isSame({ scene, size: null }, { scene, size: null }));
  for (const other of [
    null,
    { scene: { ...scene }, size: sheet.size },
    { scene, size: null },
    { scene, size: [297, 211] as const },
    { scene, size: [296, 210] as const },
  ]) {
    assert.ok(!isSame(sheet, other));
    assert.ok(!isSame(other, sheet));
  }
});

test("without a page, the area is as large as all shapes", () => {
  const area = (geometry: Geometry, width = 0) => {
    const stroke = { width, paint: null, dashes: [] };
    const shapes = [{ layer: 0, stroke, fill: undefined, geometry }];
    const items = [{ id: "", parent: null, faded: false, shapes }];
    const scene = { unitsPerMm: 10, layers: [], images: [], items };
    const { left, top, right, bottom } = sheetArea({ scene, size: null });
    return [left, top, right, bottom].map((side) => Math.round(side) + 0);
  };
  const line = { type: "polyline", points: [1, 2, 30, 4], closed: false } as const;
  assert.deepEqual(area(line, 4), [-1, 0, 32, 6]);
  assert.deepEqual(area({ type: "circle", center: [5, 5], radius: 5 }), [0, 0, 10, 10]);
  assert.deepEqual(
    area({ type: "image", image: 0, opacity: 255, corners: [10, 0, 40, 30, 0, 10] }),
    [0, 0, 40, 40],
  );
  // Quarters from the right to the bottom, and all but that, either way.
  const [right, bottom] = [
    [1000, 0],
    [0, 1000],
  ] as const;
  const quarter = { type: "arc", points: [...right, 707, 707, ...bottom] } as const;
  assert.deepEqual(area(quarter), [0, 0, 1000, 1000]);
  for (const [from, to] of [
    [right, bottom],
    [bottom, right],
  ] as const) {
    const most = { type: "arc", points: [...from, -707, -707, ...to] } as const;
    assert.deepEqual(area(most), [-1000, -1000, 1000, 1000]);
  }
  assert.deepEqual(area({ type: "arc", points: [0, 0, 1, 1, 2, 2] }), [0, 0, 2, 2]);
});

test("images are left out if they have too many pixels", () => {
  const image = (width: number, height: number) => {
    return { mediaType: "image/png", width, height, data: new Uint8Array() };
  };
  const [small, half, huge] = [image(100, 100), image(8_192, 4_096), image(16_384, 16_384)];
  assert.deepEqual([...shownImages([huge, small, half, small])], [small, half]);
  const other = { ...half };
  assert.deepEqual([...shownImages([half, half, other, small])], [half, other]);
  assert.equal(shownImages([image(2 ** 32 - 1, 2 ** 32 - 1)]).size, 0);
});
