import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { type Scene, SceneError, changeScene, decodeScene } from "../src/scene.ts";

/** The same files that the Rust tests check. */
function example(name: string): Uint8Array {
  const file = new URL(`../../crates/kanga-scene/tests/examples/${name}.hex`, import.meta.url);
  return Buffer.from(readFileSync(file, "utf8").replaceAll(/\s/g, ""), "hex");
}

const [MIN, MAX] = [-(2 ** 31), 2 ** 31 - 1];
const red = [255, 0, 1, 128] as const;
const solid = { width: 1524, paint: null, dashes: [] };
const dashed = { width: 300, paint: red, dashes: [10, 2 ** 32 - 1] };
const png = (width: number, height: number, ...data: number[]) => ({
  mediaType: "image/png",
  width,
  height,
  data: new Uint8Array(data),
});
const id = (digit: number) => `0${digit}`.repeat(16);
const empty = (digit: number) => ({ id: id(digit), parent: null, faded: false, shapes: [] });
const polyline = (points: number[], closed: boolean) =>
  ({ type: "polyline", points, closed }) as const;

const before: Scene = {
  unitsPerMm: 10_000,
  layers: [
    { name: "Größe", color: [1, 2, 3, 255] },
    { name: "Wires", color: [0, 150, 0, 200] },
  ],
  images: [png(1, 200, 1, 2, 3), png(2 ** 32 - 1, 0, 0, 255)],
  items: [
    {
      ...empty(1),
      shapes: [
        {
          layer: 1,
          stroke: solid,
          fill: undefined,
          geometry: polyline([MIN, MAX, MAX, MIN], false),
        },
        {
          layer: 1,
          stroke: dashed,
          fill: red,
          geometry: polyline([0, 0, 10, 0, 10, 10], true),
        },
        { layer: 1, stroke: dashed, fill: undefined, geometry: polyline([], true) },
      ],
    },
    {
      id: id(2),
      parent: id(1),
      faded: true,
      shapes: [
        {
          layer: 0,
          stroke: null,
          fill: null,
          geometry: { type: "circle", center: [64, -64], radius: 2 ** 32 - 1 },
        },
        {
          layer: 1,
          stroke: solid,
          fill: undefined,
          geometry: { type: "lines", lines: [[1, 2, 3, 4], [], [5, 6]] },
        },
        {
          layer: 1,
          stroke: solid,
          fill: undefined,
          geometry: { type: "arc", points: [1, 0, 0, 1, -1, 0] },
        },
        {
          layer: 1,
          stroke: null,
          fill: undefined,
          geometry: { type: "image", image: 1, opacity: 77, corners: [MIN, MIN, MAX, MAX, 3, 4] },
        },
      ],
    },
    empty(3),
    empty(4),
  ],
};

test("scenes are decoded", () => {
  assert.deepEqual(decodeScene(example("before")), before);
});

test("changes are applied", () => {
  const scene = decodeScene(example("before"));
  const changed = changeScene(scene, example("change"));
  assert.deepEqual(changed, decodeScene(example("after")));
  assert.notDeepEqual(changed, before);
  // The old one stays as it was, and what did not change is shared.
  assert.deepEqual(scene, before);
  assert.equal(changed.items[0], scene.items[0]);
  assert.equal(changed.images[0], scene.images[1]);
});

test("changes to other scenes are errors", () => {
  const scene = { ...before, items: before.items.slice(0, 2) };
  assert.throws(() => changeScene(scene, example("change")), SceneError);
  assert.throws(() => changeScene({ ...before, images: [] }, example("change")), SceneError);
});

test("bad bytes are errors", () => {
  const bytes = example("before");
  assert.throws(() => decodeScene(example("change")), SceneError);
  assert.throws(() => decodeScene(new Uint8Array([...bytes, 0])), SceneError);
  for (let end = 0; end < bytes.length; end++) {
    assert.throws(() => decodeScene(bytes.subarray(0, end)), SceneError);
  }
  for (let at = 0; at < bytes.length; at++) {
    for (let value = 0; value < 256; value++) {
      const changed = new Uint8Array(bytes);
      changed[at] = value;
      try {
        decodeScene(changed);
      } catch (error) {
        assert.ok(error instanceof SceneError, `${error}`);
      }
    }
  }
});
