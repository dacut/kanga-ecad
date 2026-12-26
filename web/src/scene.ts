/**
 * Drawings, as `kanga-scene` describes them, and their transfer format. See
 * `crates/kanga-scene/src/lib.rs` for what they mean and `codec.rs` for the format.
 */

/** Red, green, blue, and opacity, each from 0 to 255. */
export type Color = readonly [number, number, number, number];

/** A color, or `null` for that of the layer. */
export type Paint = Color | null;

/** Coordinates in turn: x, y, x, y, ... with y pointing down. */
export type Points = readonly number[];

export interface Layer {
  readonly name: string;
  readonly color: Color;
}

export interface Image {
  readonly mediaType: string;
  /** In pixels. Decoding it takes memory for all of them, however small the file is. */
  readonly width: number;
  readonly height: number;
  readonly data: Uint8Array<ArrayBuffer>;
}

export interface Stroke {
  /** Zero is the thinnest visible line. */
  readonly width: number;
  readonly paint: Paint;
  /** Lengths of dashes and gaps in turn. Empty for a solid line. */
  readonly dashes: readonly number[];
}

export type Geometry =
  | { readonly type: "polyline"; readonly points: Points; readonly closed: boolean }
  | { readonly type: "lines"; readonly lines: readonly Points[] }
  | { readonly type: "circle"; readonly center: Points; readonly radius: number }
  /** From the first point through the second to the third. */
  | { readonly type: "arc"; readonly points: Points }
  /** The corners are the top left, top right, and bottom left ones. */
  | {
      readonly type: "image";
      readonly image: number;
      readonly corners: Points;
      readonly opacity: number;
    };

export interface Shape {
  readonly layer: number;
  readonly stroke: Stroke | null;
  /** `undefined` if there is no fill. */
  readonly fill: Paint | undefined;
  readonly geometry: Geometry;
}

export interface Item {
  /** 32 hexadecimal digits. */
  readonly id: string;
  readonly parent: string | null;
  readonly faded: boolean;
  readonly shapes: readonly Shape[];
}

export interface Scene {
  readonly unitsPerMm: number;
  readonly layers: readonly Layer[];
  readonly images: readonly Image[];
  readonly items: readonly Item[];
}

interface SceneChange {
  readonly unitsPerMm: number;
  readonly layers: readonly Layer[];
  /** New images, and the old indices of those that are kept. */
  readonly images: readonly (Image | number)[];
  readonly items: readonly {
    readonly kept: number;
    readonly removed: number;
    readonly added: readonly Item[];
  }[];
}

/** The only version of the transfer format that this reads. */
const VERSION = 3;

/** Bytes are not a scene, or a change does not fit the scene. */
export class SceneError extends Error {
  override name = "SceneError";
}

export function decodeScene(bytes: Uint8Array): Scene {
  const input = new Input(bytes, "KSCN");
  const unitsPerMm = input.number();
  const layers = input.list(decodeLayer);
  const images = input.list(decodeImage);
  const items = input.list(decodeItem);
  input.end();
  const scene = { unitsPerMm, layers, images, items };
  check(items, scene);
  return scene;
}

/**
 * The scene that a change turns `scene` into. Items and images that stay are the same objects. It
 * is an error if the change is for another scene, as far as that can be seen.
 */
export function changeScene(scene: Scene, bytes: Uint8Array): Scene {
  const change = decodeChange(bytes);
  const { unitsPerMm, layers } = change;
  const images = change.images.map((image) => {
    const source = typeof image === "number" ? scene.images[image] : image;
    if (!source) throw new SceneError("the change is for another scene");
    return source;
  });

  const items: Item[] = [];
  let at = 0;
  const keep = (end: number) => {
    for (; at < end; at++) items.push(scene.items[at]!);
  };
  for (const { kept, removed, added } of change.items) {
    if (at + kept + removed > scene.items.length) {
      throw new SceneError("the change is for another scene");
    }
    keep(at + kept);
    at += removed;
    for (const item of added) items.push(item);
  }
  keep(scene.items.length);

  const changed = { unitsPerMm, layers, images, items };
  check(items, changed);
  return changed;
}

function decodeChange(bytes: Uint8Array): SceneChange {
  const input = new Input(bytes, "KSCC");
  const unitsPerMm = input.number();
  const layers = input.list(decodeLayer);
  const images = input.list((input) => {
    const source = input.byte();
    if (source > 1) throw new SceneError("unknown source of an image");
    return source === 0 ? input.number() : decodeImage(input);
  });
  const items = input.list((input) => ({
    kept: input.number(),
    removed: input.number(),
    added: input.list(decodeItem),
  }));
  input.end();
  return { unitsPerMm, layers, images, items };
}

/** Checks that the scene has the layers and images of its items. */
function check(items: readonly Item[], { layers, images }: Scene) {
  for (const { shapes } of items) {
    for (const { layer, geometry } of shapes) {
      if (layer >= layers.length) throw new SceneError("a layer does not exist");
      if (geometry.type === "image" && geometry.image >= images.length) {
        throw new SceneError("an image does not exist");
      }
    }
  }
}

/** Bytes that are being decoded. */
class Input {
  private readonly bytes: Uint8Array;
  private at = 0;

  /** The point before the next one in the same item. */
  private x = 0;
  private y = 0;

  constructor(bytes: Uint8Array, magic: string) {
    this.bytes = bytes;
    const found = String.fromCharCode(...this.take(magic.length));
    if (found !== magic) throw new SceneError(`expected ${magic}`);
    const version = this.byte();
    if (version !== VERSION) throw new SceneError(`version ${version} is not supported`);
  }

  end() {
    if (this.at !== this.bytes.length) throw new SceneError("bytes after the end");
  }

  take(count: number): Uint8Array {
    if (count > this.bytes.length - this.at) throw new SceneError("ends too early");
    this.at += count;
    return this.bytes.subarray(this.at - count, this.at);
  }

  byte(): number {
    const byte = this.bytes[this.at];
    if (byte === undefined) throw new SceneError("ends too early");
    this.at++;
    return byte;
  }

  number(): number {
    let value = 0;
    // Without bitwise operators, which are for signed numbers.
    for (let factor = 1; factor < 2 ** 35; factor *= 128) {
      const byte = this.byte();
      value += (byte & 0x7f) * factor;
      if (byte < 0x80) {
        if (value >= 2 ** 32) break;
        return value;
      }
    }
    throw new SceneError("number too large");
  }

  text(): string {
    try {
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(
        this.take(this.number()),
      );
    } catch (error) {
      throw error instanceof SceneError ? error : new SceneError("text is not UTF-8");
    }
  }

  color(): Color {
    return [this.byte(), this.byte(), this.byte(), this.byte()];
  }

  id(): string {
    let id = "";
    for (const byte of this.take(16)) id += byte.toString(16).padStart(2, "0");
    return id;
  }

  /** The length may be a lie, so the list only grows as its elements are read. */
  list<T>(element: (input: Input) => T): T[] {
    const list: T[] = [];
    for (let left = this.number(); left > 0; left--) list.push(element(this));
    return list;
  }

  startItem() {
    this.x = this.y = 0;
  }

  points(count: number): number[] {
    const points: number[] = [];
    for (; count > 0; count--) {
      this.x = (this.x + this.distance()) | 0;
      this.y = (this.y + this.distance()) | 0;
      points.push(this.x, this.y);
    }
    return points;
  }

  private distance(): number {
    const stored = this.number();
    return (stored >>> 1) ^ -(stored & 1);
  }
}

function decodeLayer(input: Input): Layer {
  return { name: input.text(), color: input.color() };
}

function decodeImage(input: Input): Image {
  return {
    mediaType: input.text(),
    width: input.number(),
    height: input.number(),
    // A copy, so that the image does not keep all of the message.
    data: new Uint8Array(input.take(input.number())),
  };
}

function decodeItem(input: Input): Item {
  const id = input.id();
  const flags = input.byte();
  if (flags > 3) throw new SceneError("unknown kind of item");
  const parent = flags & 1 ? input.id() : null;
  input.startItem();
  return { id, parent, faded: (flags & 2) !== 0, shapes: input.list(decodeShape) };
}

function decodeShape(input: Input): Shape {
  const flags = input.byte();
  const [hasStroke, hasStrokeColor, hasDashes, hasFill, hasFillColor] = [3, 4, 5, 6, 7].map(
    (bit) => (flags & (1 << bit)) !== 0,
  );
  if (!hasStroke && (hasStrokeColor || hasDashes)) {
    throw new SceneError("color or dashes without a stroke");
  }
  if (!hasFill && hasFillColor) throw new SceneError("color without a fill");

  // The order is that of the bytes.
  const layer = input.number();
  const stroke = hasStroke
    ? {
        width: input.number(),
        paint: hasStrokeColor ? input.color() : null,
        dashes: hasDashes ? input.list((input) => input.number()) : [],
      }
    : null;
  const fill = hasFill ? (hasFillColor ? input.color() : null) : undefined;
  return { layer, stroke, fill, geometry: decodeGeometry(input, flags & 7) };
}

function decodeGeometry(input: Input, kind: number): Geometry {
  switch (kind) {
    case 0:
    case 1:
      return { type: "polyline", points: input.points(input.number()), closed: kind === 1 };
    case 2:
      return { type: "lines", lines: input.list((input) => input.points(input.number())) };
    case 3:
      return { type: "circle", center: input.points(1), radius: input.number() };
    case 4:
      return { type: "arc", points: input.points(3) };
    case 5: {
      const image = input.number();
      const opacity = input.byte();
      return { type: "image", image, opacity, corners: input.points(3) };
    }
    default:
      throw new SceneError("unknown kind of shape");
  }
}
