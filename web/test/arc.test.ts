import assert from "node:assert/strict";
import { test } from "node:test";
import { Arc } from "../src/arc.ts";

const [MIN, MAX] = [-(2 ** 31), 2 ** 31 - 1];

function lines(points: number[], maxLines = 512): number[][] {
  return Arc.through(points)!.lines(0.1, maxLines);
}

test("arcs go through their points", () => {
  const isOn = (line: readonly number[], x: number, y: number) =>
    line.some((_, at) => at % 2 === 0 && Math.hypot(line[at]! - x, line[at + 1]! - y) < 30);
  for (const [points, sideX, sideY] of [
    [[1000, 0, 707, 707, 0, 1000], 924, 383],
    [[1000, 0, -707, -707, 0, 1000], 0, -1000],
    [[0, 1000, 707, 707, 1000, 0], 924, 383],
    [[1000, 0, -707, 707, 0, -1000], 0, 1000],
  ] as const) {
    const [line, ...others] = lines([...points]);
    assert.ok(line && others.length === 0);
    assert.deepEqual(line.slice(-2), points.slice(-2));
    assert.ok(isOn(line, points[0], points[1]), `${points}`);
    assert.ok(isOn(line, points[2], points[3]), `${points}`);
    assert.ok(isOn(line, sideX, sideY), `${points}`);
    for (let at = 0; at < line.length; at += 2) {
      assert.ok(Math.abs(Math.hypot(line[at]!, line[at + 1]!) - 1000) < 1);
    }
  }
  assert.equal(Arc.through([0, 0, 1, 1, 2, 2]), null);
  assert.equal(Arc.through([MIN, MIN, 0, 0, MAX, MAX]), null);
});

test("points that are almost on one line", () => {
  // The middle one is between the others, so this is almost straight. All numbers but the turn are
  // too large to be exact.
  const flat = [MIN, MIN, 0, 1, MAX, MAX];
  const [line, ...others] = lines(flat);
  assert.ok(line && others.length === 0);
  for (let at = 0; at < line.length; at += 2) {
    assert.ok(Math.abs(line[at]! - line[at + 1]!) < 3, `${line[at]}, ${line[at + 1]}`);
  }

  // Here, it is beyond the end, so this is almost a full circle that goes very far away.
  for (const points of [
    [0, 0, 1_073_741_824, 1_073_741_823, 1_073_741_823, 1_073_741_822],
    [0, 0, 2_000_000, 1, 1_000_000, 0],
  ]) {
    const pieces = lines(points);
    assert.equal(pieces.length, 2);
    const [first, last] = pieces as [number[], number[]];
    assert.deepEqual(first.slice(0, 2), points.slice(0, 2));
    assert.deepEqual(last.slice(-2), points.slice(-2));
    // All numbers fit into the 36 bits that primitives have, and the ends lead away from each other.
    for (const value of pieces.flat()) assert.ok(Math.abs(value) < 2 ** 35);
    assert.ok(Math.hypot(first.at(-2)!, first.at(-1)!) > 2 ** 33);
    const away = first.at(-2)! * last[0]! + first.at(-1)! * last[1]!;
    assert.ok(away < 0, `${first.slice(-2)} and ${last.slice(0, 2)}`);
  }
});

test("the sides of arcs", () => {
  const round = (points: number[]) =>
    Arc.through(points)!
      .sides()
      .map((value) => Math.round(value) + 0);
  assert.deepEqual(round([924, 383, 707, 707, 383, 924]), []);
  // Almost a full circle, either way.
  const all = [1000, 0, 0, 1000, -1000, 0, 0, -1000];
  assert.deepEqual(round([800, 600, -1000, 0, 600, 800]), all);
  assert.deepEqual(round([600, 800, -600, 800, 800, 600]).length, 8);
  assert.deepEqual(round([600, 800, 0, 1000, -600, 800]), [0, 1000]);
  assert.deepEqual(round([-600, 800, 0, 1000, 600, 800]), [0, 1000]);
});
