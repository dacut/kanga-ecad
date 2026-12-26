import assert from "node:assert/strict";
import { test } from "node:test";
import type { Scene } from "../src/scene.ts";
import { isSame } from "../src/viewer.ts";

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
