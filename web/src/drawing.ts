/** Turns scenes into what the graphics hardware draws. */

import earcut from "earcut";
import type { Color, Geometry, Paint, Points, Scene, Stroke } from "./scene.ts";

/**
 * The bytes of a primitive, which is a line with round ends or a triangle: three points, of which
 * lines only use two; half the width of a line, or -1 for a triangle, as a 32-bit float; and a
 * color, as four bytes.
 *
 * Circles and arcs can reach beyond what the coordinates in a scene can be, so those here have 36
 * bits: first the lowest 32 bits of each, and then the other four bits of all, in a 32-bit integer
 * with those of the first coordinate lowest.
 *
 * With one kind of primitive for everything, a whole layer is drawn at once and in order.
 */
export const PRIMITIVE_BYTES = 36;

/** Primitives, by the index of the first and their count, or an image. */
export type Batch =
  | { readonly type: "primitives"; readonly start: number; readonly count: number }
  | {
      readonly type: "image";
      readonly image: number;
      readonly corners: Points;
      /** From 0 to 1. */
      readonly opacity: number;
    };

export interface Drawing {
  readonly primitives: Uint8Array<ArrayBuffer>;
  /** What to draw for the page, below all layers. */
  readonly page: readonly Batch[];
  /** What to draw for each layer of the scene, in order. */
  readonly layers: readonly (readonly Batch[])[];
}

/** Arcs are drawn as lines that are this close to them, in millimeters. */
const ARC_TOLERANCE = 0.001;

/** The most lines for an arc. */
const MAX_ARC_LINES = 512;

/** The most dashes and gaps in a line. Those with more would look solid anyway. */
const MAX_DASHES = 10_000;

/**
 * How many primitives a drawing can have before the rest of it has less detail: lines are solid, and
 * arcs have few lines. Small files can have very many dashes and arcs, which would use up the memory.
 */
const MAX_DETAILED = 4_000_000;

/** The most lines for an arc without detail. */
const COARSE_ARC_LINES = 16;

/** How wide the edge of the page is, in millimeters. */
const PAGE_EDGE = 0.1;

export interface PageStyle {
  /** The width and height in millimeters, or `null` if there is no page. */
  readonly size: readonly [number, number] | null;
  readonly color: Color;
  readonly edge: Color;
}

export function buildDrawing(scene: Scene, page: PageStyle, maxDetailed = MAX_DETAILED): Drawing {
  const builder = new Builder(scene.unitsPerMm, maxDetailed);
  if (page.size) {
    const [right, bottom] = page.size.map((mm) => Math.round(mm * scene.unitsPerMm)) as [
      number,
      number,
    ];
    const corners = [0, 0, right, 0, right, bottom, 0, bottom];
    builder.fill(corners, page.color);
    const width = Math.round(PAGE_EDGE * scene.unitsPerMm);
    builder.stroke([...corners, 0, 0], { width, dashes: [], period: 0 }, page.edge);
  }
  const pageBatches = builder.takeBatches();

  // The shapes of each layer, each with whether it is faded.
  const layers = scene.layers.map((): [Scene["items"][number]["shapes"][number], boolean][] => []);
  for (const { shapes, faded } of scene.items) {
    for (const shape of shapes) layers[shape.layer]?.push([shape, faded]);
  }

  const batches = layers.map((shapes, index) => {
    const layerColor = scene.layers[index]!.color;
    for (const [{ stroke, fill, geometry }, faded] of shapes) {
      // What is faded is halfway to the background.
      const color = (paint: Paint): Color => {
        const own = paint ?? layerColor;
        if (!faded) return own;
        const mix = (at: 0 | 1 | 2) => (own[at] + page.color[at]) >> 1;
        return [mix(0), mix(1), mix(2), own[3]];
      };
      if (geometry.type === "image") {
        builder.image(geometry, faded);
        continue;
      }
      if (fill !== undefined) builder.fillShape(geometry, color(fill));
      if (stroke) builder.strokeShape(geometry, stroke, color(stroke.paint));
    }
    return builder.takeBatches();
  });
  return { primitives: builder.primitives(), page: pageBatches, layers: batches };
}

class Builder {
  private readonly tolerance: number;
  private readonly maxDetailed: number;
  private data = new DataView(new ArrayBuffer(1024 * PRIMITIVE_BYTES));
  private count = 0;
  private batches: Batch[] = [];

  /** The first primitive that is not in a batch yet. */
  private start = 0;

  constructor(unitsPerMm: number, maxDetailed: number) {
    this.tolerance = ARC_TOLERANCE * unitsPerMm;
    this.maxDetailed = maxDetailed;
  }

  private get isDetailed() {
    return this.count < this.maxDetailed;
  }

  private get maxArcLines() {
    return this.isDetailed ? MAX_ARC_LINES : COARSE_ARC_LINES;
  }

  primitives(): Uint8Array<ArrayBuffer> {
    return new Uint8Array(this.data.buffer, 0, this.count * PRIMITIVE_BYTES);
  }

  takeBatches(): Batch[] {
    this.finishBatch();
    const batches = this.batches;
    this.batches = [];
    return batches;
  }

  image({ image, corners, opacity }: Geometry & { type: "image" }, faded: boolean) {
    this.finishBatch();
    this.batches.push({
      type: "image",
      image,
      corners,
      opacity: (opacity / 255) * (faded ? 0.5 : 1),
    });
  }

  fillShape(geometry: Geometry, color: Color) {
    switch (geometry.type) {
      case "polyline":
        return this.fill(geometry.points, color);
      case "arc":
        return this.fill(arcLine(geometry.points, this.tolerance, this.maxArcLines), color);
      case "circle": {
        // A line without length and with round ends.
        const [x, y] = geometry.center as [number, number];
        return this.line(x, y, x, y, geometry.radius, color);
      }
    }
  }

  strokeShape(geometry: Geometry, { width, dashes }: Stroke, color: Color) {
    const stroke = { width, dashes, period: total(dashes) };
    switch (geometry.type) {
      case "polyline": {
        const { points, closed } = geometry;
        const line = closed && points.length > 2 ? [...points, points[0]!, points[1]!] : points;
        return this.stroke(line, stroke, color);
      }
      case "lines":
        for (const line of geometry.lines) this.stroke(line, stroke, color);
        return;
      case "arc":
        return this.stroke(
          arcLine(geometry.points, this.tolerance, this.maxArcLines),
          stroke,
          color,
        );
      case "circle": {
        const [x, y] = geometry.center as [number, number];
        const { tolerance, maxArcLines } = this;
        const circle = arcPoints(x, y, geometry.radius, 0, 2 * Math.PI, tolerance, maxArcLines);
        return this.stroke(circle, stroke, color);
      }
    }
  }

  fill(points: Points, color: Color) {
    const triangles = earcut(points as number[]);
    for (let at = 0; at < triangles.length; at += 3) {
      const corners = [0, 1, 2].flatMap((corner) => {
        const index = triangles[at + corner]! * 2;
        return [points[index]!, points[index + 1]!];
      });
      this.add(corners, -1, color);
    }
  }

  stroke(points: Points, { width, dashes, period }: Pen, color: Color) {
    const radius = width / 2;
    if (points.length === 2) {
      this.line(points[0]!, points[1]!, points[0]!, points[1]!, radius, color);
    }
    const isDashed = width > 0 && this.isDetailed;
    const lines = (isDashed ? dashedLines(points, dashes, period) : null) ?? [points];
    for (const line of lines) {
      for (let at = 0; at + 3 < line.length; at += 2) {
        this.line(line[at]!, line[at + 1]!, line[at + 2]!, line[at + 3]!, radius, color);
      }
    }
  }

  private line(x1: number, y1: number, x2: number, y2: number, radius: number, color: Color) {
    this.add([x1, y1, x2, y2, x2, y2], radius, color);
  }

  private add(points: Points, radius: number, color: Color) {
    let at = this.count * PRIMITIVE_BYTES;
    if (at === this.data.byteLength) {
      const larger = new Uint8Array(at * 2);
      larger.set(new Uint8Array(this.data.buffer));
      this.data = new DataView(larger.buffer);
    }
    let high = 0;
    for (const [index, coordinate] of points.entries()) {
      const rounded = Math.round(coordinate);
      // This takes the lowest bits.
      this.data.setInt32(at, rounded, true);
      high |= (Math.floor(rounded / 2 ** 32) & 15) << (4 * index);
      at += 4;
    }
    this.data.setInt32(at, high, true);
    this.data.setFloat32(at + 4, radius, true);
    for (const [index, part] of color.entries()) this.data.setUint8(at + 8 + index, part);
    this.count++;
  }

  private finishBatch() {
    const count = this.count - this.start;
    if (count > 0) this.batches.push({ type: "primitives", start: this.start, count });
    this.start = this.count;
  }
}

/** How lines are drawn. The period is how long all dashes and gaps are together. */
type Pen = Pick<Stroke, "width" | "dashes"> & { readonly period: number };

function total(lengths: readonly number[]): number {
  return lengths.reduce((sum, length) => sum + length, 0);
}

/** The circle that an arc is part of. Angles are in radians, clockwise from the right. */
export interface ArcCircle {
  readonly x: number;
  readonly y: number;
  readonly radius: number;
  readonly from: number;
  /** How far it turns: less than zero if that is counterclockwise. */
  readonly sweep: number;
}

/** The circle of an arc through three points, or `null` if they are on one line. */
export function arcCircle(points: Points): ArcCircle | null {
  const [startX, startY, midX, midY, endX, endY] = points as [
    number,
    number,
    number,
    number,
    number,
    number,
  ];
  // Measured from the start, so that the numbers stay small.
  const [ax, ay, bx, by] = [midX - startX, midY - startY, endX - startX, endY - startY];
  const turn = ax * by - ay * bx;
  if (turn === 0) return null;

  const [a, b] = [ax * ax + ay * ay, bx * bx + by * by];
  const x = (by * a - ay * b) / (2 * turn);
  const y = (ax * b - bx * a) / (2 * turn);
  const from = Math.atan2(-y, -x);
  let sweep = Math.atan2(by - y, bx - x) - from;
  // It turns the way that its points do.
  if (turn > 0 && sweep <= 0) sweep += 2 * Math.PI;
  if (turn < 0 && sweep >= 0) sweep -= 2 * Math.PI;
  return { x: startX + x, y: startY + y, radius: Math.hypot(x, y), from, sweep };
}

/** An arc through three points as connected lines. */
export function arcLine(points: Points, tolerance: number, maxLines = MAX_ARC_LINES): Points {
  const circle = arcCircle(points);
  if (!circle) return points;
  const { x, y, radius, from, sweep } = circle;
  const line = arcPoints(x, y, radius, from, sweep, tolerance, maxLines);
  // The ends are known better than that.
  line.splice(0, 2, points[0]!, points[1]!);
  line.splice(-2, 2, points[4]!, points[5]!);
  return line;
}

function arcPoints(
  x: number,
  y: number,
  radius: number,
  from: number,
  sweep: number,
  tolerance: number,
  maxLines: number,
): number[] {
  // How far each line can turn before its middle is too far from the arc.
  const step = 2 * Math.acos(Math.max(0, 1 - tolerance / radius));
  const count = Math.min(maxLines, Math.max(1, Math.ceil(Math.abs(sweep) / step) || 1));
  const points: number[] = [];
  for (let index = 0; index <= count; index++) {
    const angle = from + (sweep * index) / count;
    points.push(x + radius * Math.cos(angle), y + radius * Math.sin(angle));
  }
  return points;
}

/** The dashes of a line, each as connected lines, or `null` if it is drawn solid. */
export function dashedLines(
  points: Points,
  dashes: readonly number[],
  period = total(dashes),
): number[][] | null {
  let length = 0;
  for (let at = 0; at + 3 < points.length; at += 2) {
    length += Math.hypot(points[at + 2]! - points[at]!, points[at + 3]! - points[at + 1]!);
  }
  // Any number of them can be at the start of the last period, as some have no length.
  if (period <= 0 || (Math.floor(length / period) + 1) * dashes.length > MAX_DASHES) return null;

  const lines: number[][] = [];
  // With an odd number of lengths, what is a dash the first time is a gap the next.
  let index = 0;
  let left = dashes[0]!;
  let dash: number[] | null = [points[0]!, points[1]!];
  for (let at = 0; at + 3 < points.length; at += 2) {
    const [x, y] = [points[at]!, points[at + 1]!];
    const [dx, dy] = [points[at + 2]! - x, points[at + 3]! - y];
    const side = Math.hypot(dx, dy);
    let done = 0;
    while (side - done > left) {
      done += left;
      const [endX, endY] = [x + (dx * done) / side, y + (dy * done) / side];
      if (dash) {
        dash.push(endX, endY);
        lines.push(dash);
      }
      index++;
      left = dashes[index % dashes.length]!;
      dash = index % 2 === 0 ? [endX, endY] : null;
    }
    left -= side - done;
    dash?.push(points[at + 2]!, points[at + 3]!);
  }
  if (dash && dash.length > 2) lines.push(dash);
  return lines;
}
