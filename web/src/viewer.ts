/** Shows a drawing in an element of a page, to look around in. */

import { Camera, type Rectangle } from "./camera.ts";
import { arcCircle } from "./drawing.ts";
import { Renderer, type Theme } from "./renderer.ts";
import type { Geometry, Points, Scene } from "./scene.ts";

export interface Sheet {
  readonly scene: Scene;
  /** The width and height of the page in millimeters, if there is one. */
  readonly size: readonly [number, number] | null;
}

export const DEFAULT_THEME: Theme = {
  background: [214, 214, 210, 255],
  page: [250, 250, 247, 255],
  pageEdge: [170, 170, 165, 255],
};

/** What is shown if there is neither a page nor anything else, in millimeters. */
const EMPTY_SIZE = [100, 100] as const;

/** How far a key moves the drawing, as part of the window. */
const KEY_STEP = 0.1;
const KEY_ZOOM = 1.25;

export class Viewer {
  private readonly container: HTMLElement;
  private readonly canvas = document.createElement("canvas");
  private readonly camera = new Camera();
  private readonly renderer: Renderer;
  private readonly resizes: ResizeObserver;
  private readonly pointers = new Map<number, { x: number; y: number }>();
  private sheet: Sheet | null = null;
  private hidden: ReadonlySet<string> = new Set();
  private frame = 0;

  /** Whether the user has not moved the drawing since it was fitted to the window. */
  private isFitted = true;

  /** It fills `container`. Fails if the browser has no WebGL2. */
  constructor(container: HTMLElement, theme: Theme = DEFAULT_THEME) {
    const { canvas } = this;
    this.container = container;
    this.renderer = new Renderer(canvas, theme, () => this.redraw());
    canvas.className = "kanga-viewer";
    canvas.tabIndex = 0;
    canvas.setAttribute("role", "img");
    canvas.style.cssText = "display: block; width: 100%; height: 100%; touch-action: none";
    this.label = "Drawing";
    container.append(canvas);

    canvas.addEventListener("wheel", (event) => this.onWheel(event), { passive: false });
    canvas.addEventListener("pointerdown", (event) => this.onPointerDown(event));
    canvas.addEventListener("pointermove", (event) => this.onPointerMove(event));
    for (const type of ["pointerup", "pointercancel"] as const) {
      canvas.addEventListener(type, (event) => this.pointers.delete(event.pointerId));
    }
    canvas.addEventListener("keydown", (event) => this.onKey(event));
    this.resizes = new ResizeObserver(() => this.onResize());
    this.resizes.observe(container);
  }

  /** What a screen reader says that this is. */
  set label(label: string) {
    this.canvas.setAttribute("aria-label", label);
  }

  /** Shows a sheet, or nothing. All of it is shown first. */
  show(sheet: Sheet | null) {
    this.update(sheet);
    this.fit();
  }

  /** Shows a new revision of the same sheet, in the same place. */
  update(sheet: Sheet | null) {
    // Preparing a large drawing takes time.
    if (isSame(sheet, this.sheet)) return;
    this.sheet = sheet;
    this.renderer.setScene(sheet?.scene ?? null, sheet?.size ?? null);
    this.redraw();
  }

  /** Hides the layers with these names, and shows all others. */
  hideLayers(names: ReadonlySet<string>) {
    this.hidden = names;
    this.redraw();
  }

  /** Shows all of the sheet. */
  fit() {
    const { camera, sheet } = this;
    this.isFitted = true;
    if (sheet) camera.fit(sheetArea(sheet), sheet.scene.unitsPerMm);
    this.redraw();
  }

  zoom(factor: number, x = this.camera.width / 2, y = this.camera.height / 2) {
    if (!this.sheet) return;
    this.isFitted = false;
    this.camera.zoom(factor, x, y, this.sheet.scene.unitsPerMm);
    this.redraw();
  }

  pan(dx: number, dy: number) {
    this.isFitted = false;
    this.camera.pan(dx, dy);
    this.redraw();
  }

  /** Removes the viewer from the page. It cannot be used afterwards. */
  destroy() {
    cancelAnimationFrame(this.frame);
    this.resizes.disconnect();
    this.canvas.remove();
  }

  private redraw() {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      const { camera, canvas } = this;
      // Not only when the window changes its size, as it can also move to another screen. Setting
      // them clears the drawing, even if they are the same.
      const width = Math.round(camera.width * devicePixelRatio);
      const height = Math.round(camera.height * devicePixelRatio);
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      this.renderer.draw(camera, this.hidden);
    });
  }

  private onResize() {
    const { camera, container } = this;
    camera.width = Math.max(1, container.clientWidth);
    camera.height = Math.max(1, container.clientHeight);
    if (this.isFitted) this.fit();
    else this.redraw();
  }

  /** Where an event is in the canvas. */
  private place(event: MouseEvent): [number, number] {
    const { left, top } = this.canvas.getBoundingClientRect();
    return [event.clientX - left, event.clientY - top];
  }

  private onWheel(event: WheelEvent) {
    event.preventDefault();
    // Some browsers count in lines or pages.
    const unit = [1, 16, this.camera.height][event.deltaMode] ?? 1;
    const [dx, dy] = [event.deltaX * unit, event.deltaY * unit];
    if (event.shiftKey) {
      this.pan(-dx, -dy);
      return;
    }
    // Pinching a touchpad comes as small turns of the wheel with the control key.
    const speed = event.ctrlKey ? 0.01 : 0.002;
    this.zoom(Math.exp(-dy * speed), ...this.place(event));
  }

  private onPointerDown(event: PointerEvent) {
    // Other buttons may open a menu.
    if (event.button > 1) return;
    // Otherwise the middle button scrolls the page in some browsers.
    if (event.button === 1) event.preventDefault();
    const [x, y] = this.place(event);
    this.pointers.set(event.pointerId, { x, y });
    this.canvas.setPointerCapture(event.pointerId);
  }

  private onPointerMove(event: PointerEvent) {
    const pointer = this.pointers.get(event.pointerId);
    if (!pointer) return;
    const [x, y] = this.place(event);
    const other = [...this.pointers].find(([id]) => id !== event.pointerId)?.[1];
    const [dx, dy] = [x - pointer.x, y - pointer.y];
    if (other) {
      // What is under both fingers stays there, except that nothing is turned.
      const before = Math.hypot(pointer.x - other.x, pointer.y - other.y);
      const after = Math.hypot(x - other.x, y - other.y);
      this.pan(dx / 2, dy / 2);
      if (before > 0 && after > 0) {
        this.zoom(after / before, (x + other.x) / 2, (y + other.y) / 2);
      }
    } else {
      this.pan(dx, dy);
    }
    Object.assign(pointer, { x, y });
  }

  private onKey(event: KeyboardEvent) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const { width, height } = this.camera;
    switch (event.key) {
      case "ArrowLeft":
        this.pan(width * KEY_STEP, 0);
        break;
      case "ArrowRight":
        this.pan(-width * KEY_STEP, 0);
        break;
      case "ArrowUp":
        this.pan(0, height * KEY_STEP);
        break;
      case "ArrowDown":
        this.pan(0, -height * KEY_STEP);
        break;
      case "+":
      case "=":
        this.zoom(KEY_ZOOM);
        break;
      case "-":
        this.zoom(1 / KEY_ZOOM);
        break;
      case "0":
      case "Home":
        this.fit();
        break;
      default:
        return;
    }
    event.preventDefault();
  }
}

/** Whether two sheets look the same because nothing in them was replaced. */
export function isSame(a: Sheet | null, b: Sheet | null): boolean {
  return a?.scene === b?.scene && a?.size?.[0] === b?.size?.[0] && a?.size?.[1] === b?.size?.[1];
}

/** Points that reach as far as the shape does. */
function outline(geometry: Geometry & { type: "polyline" | "arc" | "image" }): Points {
  switch (geometry.type) {
    case "polyline":
      return geometry.points;
    case "image": {
      const { corners } = geometry;
      const fourth = [0, 1].map((axis) => corners[2 + axis]! + corners[4 + axis]! - corners[axis]!);
      return [...corners, ...fourth];
    }
    case "arc": {
      const circle = arcCircle(geometry.points);
      if (!circle) return geometry.points;
      const { x, y, radius, from, sweep } = circle;
      // Besides its ends, it can only reach farthest at the sides, the top, and the bottom of the
      // circle.
      const points = [...geometry.points];
      const [first, last] = [Math.min(from, from + sweep), Math.max(from, from + sweep)];
      const quarter = Math.PI / 2;
      for (let turn = Math.ceil(first / quarter); turn * quarter <= last; turn++) {
        points.push(x + radius * Math.cos(turn * quarter), y + radius * Math.sin(turn * quarter));
      }
      return points;
    }
  }
}

/** The page, or without one, all that is drawn. */
export function sheetArea({ scene, size }: Sheet): Rectangle {
  if (size) {
    const [width, height] = size;
    return { left: 0, top: 0, right: width * scene.unitsPerMm, bottom: height * scene.unitsPerMm };
  }
  let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
  const add = (x: number, y: number, margin: number) => {
    left = Math.min(left, x - margin);
    top = Math.min(top, y - margin);
    right = Math.max(right, x + margin);
    bottom = Math.max(bottom, y + margin);
  };
  for (const { geometry, stroke } of scene.items.flatMap((item) => item.shapes)) {
    const margin = (stroke?.width ?? 0) / 2;
    if (geometry.type === "circle") {
      add(geometry.center[0]!, geometry.center[1]!, geometry.radius + margin);
      continue;
    }
    for (const line of geometry.type === "lines" ? geometry.lines : [outline(geometry)]) {
      for (let at = 0; at < line.length; at += 2) add(line[at]!, line[at + 1]!, margin);
    }
  }
  if (left > right) {
    const [width, height] = EMPTY_SIZE;
    return { left: 0, top: 0, right: width * scene.unitsPerMm, bottom: height * scene.unitsPerMm };
  }
  return { left, top, right, bottom };
}
