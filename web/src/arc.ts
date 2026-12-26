/** Arcs through three points. */

import type { Points } from "./scene.ts";

/**
 * How far from its ends an arc is drawn. The circle of points that are almost on one line can be
 * larger than any number that the graphics hardware has, and than any screen could show.
 */
const REACH = 2 ** 34;

/**
 * An arc, which is described by its ends and how far it turns. Its circle's center and radius can be
 * so large that rounding them would move the arc.
 */
export class Arc {
  private readonly start: readonly [number, number];
  private readonly end: readonly [number, number];
  /** The angle of the line from the start to the end, clockwise from the right, in radians. */
  private readonly direction: number;
  /** 1 if it goes clockwise, and -1 if counterclockwise. */
  private readonly sign: number;
  /** Half of the angle that it turns, and half of what is missing to a full circle. */
  private readonly half: number;
  private readonly missingHalf: number;
  readonly diameter: number;

  /** `null` if the points, which have to be integers, are on one line. */
  static through(points: Points): Arc | null {
    // These numbers can have more digits than floating point ones, and nearly cancel each other.
    const [startX, startY, midX, midY, endX, endY] = points.map(BigInt) as [
      bigint,
      bigint,
      bigint,
      bigint,
      bigint,
      bigint,
    ];
    const [bx, by, cx, cy] = [midX - startX, midY - startY, endX - startX, endY - startY];
    const turn = bx * cy - by * cx;
    if (turn === 0n) return null;
    return new Arc(points, Number(turn), Number(bx * (bx - cx) + by * (by - cy)));
  }

  /** `turn` and `dot` are the products of the lines from the middle point to the ends. */
  private constructor(points: Points, turn: number, dot: number) {
    this.start = [points[0]!, points[1]!];
    this.end = [points[4]!, points[5]!];
    const [x, y] = [this.end[0] - this.start[0], this.end[1] - this.start[1]];
    this.direction = Math.atan2(y, x);
    this.sign = Math.sign(turn);
    // The angle between those lines is half of what is missing.
    this.half = Math.atan2(Math.abs(turn), -dot);
    this.missingHalf = Math.atan2(Math.abs(turn), dot);
    this.diameter = Math.hypot(x, y) * (Math.hypot(turn, dot) / Math.abs(turn));
  }

  /** The arc as connected lines, or if it is very large, those at its start and those at its end. */
  lines(tolerance: number, maxLines: number): number[][] {
    const whole = 2 * this.half;
    const reach =
      this.diameter > REACH ? 2 * Math.asin(REACH / this.diameter) : Number.POSITIVE_INFINITY;
    const piece = (angle: number, place: (angle: number) => [number, number]) => {
      const count = lineCount(angle, this.diameter, tolerance, maxLines);
      return Array.from({ length: count + 1 }, (_, index) => place((angle * index) / count));
    };
    if (whole <= reach) {
      const line = piece(whole, (angle) => this.fromStart(angle));
      line[line.length - 1] = [...this.end];
      return [line.flat()];
    }
    const atStart = piece(reach, (angle) => this.fromStart(angle));
    const rest = Math.max(0, reach - 2 * this.missingHalf);
    const atEnd = piece(rest, (angle) => this.fromEnd(angle)).reverse();
    return [atStart.flat(), atEnd.flat()];
  }

  /** The points that are farthest to the right, bottom, left, and top of its circle, if it has them. */
  sides(): number[] {
    const radius = this.direction - this.sign * (this.half + Math.PI / 2);
    return [0, 1, 2, 3].flatMap((quarter) => {
      const angle = this.sign * ((quarter * Math.PI) / 2 - radius);
      const turned = angle - Math.floor(angle / (2 * Math.PI)) * 2 * Math.PI;
      return turned < 2 * this.half ? this.fromStart(turned) : [];
    });
  }

  /** The place after turning by an angle. */
  private fromStart(angle: number): [number, number] {
    const direction = this.direction + this.sign * (angle / 2 - this.half);
    return this.away(this.start, angle, direction);
  }

  /** The place before turning by an angle until the end. */
  private fromEnd(angle: number): [number, number] {
    const direction = this.direction + Math.PI - this.sign * (angle / 2 - this.half);
    return this.away(this.end, angle, direction);
  }

  private away([x, y]: readonly [number, number], angle: number, direction: number) {
    const distance = this.diameter * Math.sin(angle / 2);
    return [x + distance * Math.cos(direction), y + distance * Math.sin(direction)] as [
      number,
      number,
    ];
  }
}

/** How many lines to draw for part of a circle, so that they are as close to it as `tolerance`. */
export function lineCount(
  angle: number,
  diameter: number,
  tolerance: number,
  maxLines: number,
): number {
  // How far each line can turn before its middle is too far away.
  const step = 4 * Math.asin(Math.sqrt(Math.min(0.5, tolerance / diameter)));
  return Math.min(maxLines, Math.max(1, Math.ceil(angle / step) || 1));
}
