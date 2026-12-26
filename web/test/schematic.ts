/** Schematics for tests that look at the colors of drawings. */

/** The page is A4, in millimeters. */
export const [WIDTH, HEIGHT] = [297, 210];

export const PAGE = [250, 250, 247];
export const RED = [255, 0, 0];
export const BLUE = [0, 0, 255];

/** A schematic with a thick red wire across the page at a height in millimeters. */
export function schematic(id: number, y: number, more = ""): string {
  return `(kicad_sch (version 20250114) (generator "test")
    (uuid "00000000-0000-0000-0000-00000000000${id}") (paper "A4") (lib_symbols)
    (wire (pts (xy 20 ${y}) (xy 180 ${y})) (stroke (width 4) (type solid) (color 255 0 0 1))
      (uuid "00000000-0000-0000-0000-000000000002")) ${more})`;
}

/**
 * Where a place in millimeters is in a drawing of some size, when all of the page is shown, and how
 * large a millimeter is.
 */
export function placeInDrawing(
  size: { readonly width: number; readonly height: number },
  x: number,
  y: number,
): { x: number; y: number; scale: number } {
  const scale = Math.min(size.width / WIDTH, size.height / HEIGHT) * 0.95;
  return {
    x: size.width / 2 + (x - WIDTH / 2) * scale,
    y: size.height / 2 + (y - HEIGHT / 2) * scale,
    scale,
  };
}

/** Whether colors are about the same, as they may be converted for the screen. */
export function isNear(color: readonly number[], expected: readonly number[]): boolean {
  return (
    color.length === expected.length &&
    color.every((part, index) => Math.abs(part - expected[index]!) <= 12)
  );
}
