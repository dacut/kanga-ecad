/** Which part of a drawing is shown. */

/**
 * The closest and farthest that a drawing can be seen from, in pixels for each millimeter. Those that
 * need it can be seen from farther away, until all of them fits.
 */
const MAX_PIXELS_PER_MM = 500;
const MIN_PIXELS_PER_MM = 0.05;

/** How much of the window the page takes. */
const FIT = 0.95;

export interface Rectangle {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

/** All sizes are in CSS pixels. */
export class Camera {
  /** What is in the middle of the window, in the units of the drawing. */
  x = 0;
  y = 0;

  /** Pixels for each unit. */
  scale = 1;

  width = 1;
  height = 1;

  /** What there is to see, in the units of the drawing. */
  area: Rectangle = { left: 0, top: 0, right: 1, bottom: 1 };

  /** The position in the drawing of a pixel. */
  toDrawing(x: number, y: number): [number, number] {
    return [
      this.x + (x - this.width / 2) / this.scale,
      this.y + (y - this.height / 2) / this.scale,
    ];
  }

  pan(dx: number, dy: number) {
    this.x -= dx / this.scale;
    this.y -= dy / this.scale;
  }

  /** Zooms, with what is at a pixel staying there. */
  zoom(factor: number, x: number, y: number, unitsPerMm: number) {
    const [oldX, oldY] = this.toDrawing(x, y);
    const min = Math.min(MIN_PIXELS_PER_MM / unitsPerMm, this.fittingScale());
    this.scale = Math.min(MAX_PIXELS_PER_MM / unitsPerMm, Math.max(min, this.scale * factor));
    const [newX, newY] = this.toDrawing(x, y);
    this.x += oldX - newX;
    this.y += oldY - newY;
  }

  /** Shows all of the area. */
  fit(unitsPerMm: number) {
    const { left, top, right, bottom } = this.area;
    this.x = (left + right) / 2;
    this.y = (top + bottom) / 2;
    const scale = this.fittingScale();
    this.scale = Number.isFinite(scale) ? scale : 1 / unitsPerMm;
    this.zoom(1, this.width / 2, this.height / 2, unitsPerMm);
  }

  /** The scale at which all of the area is seen: infinite if it is a single point. */
  private fittingScale(): number {
    const { left, top, right, bottom } = this.area;
    return Math.min(this.width / (right - left), this.height / (bottom - top)) * FIT;
  }
}
