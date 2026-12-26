/** Draws with WebGL2. */

import type { Camera } from "./camera.ts";
import {
  type Batch,
  type Drawing,
  PRIMITIVE_BYTES,
  type PageStyle,
  buildDrawing,
} from "./drawing.ts";
import type { Color, Image, Points, Scene } from "./scene.ts";

/** The most pixels in all images of a drawing. Decoded, each takes four bytes, or somewhat more. */
const MAX_IMAGE_PIXELS = 2 ** 26;

const TO_CLIP = `
  uniform vec2 size;

  vec4 toClip(vec2 pixels) {
    return vec4((pixels / size * 2.0 - 1.0) * vec2(1, -1), 0, 1);
  }
`;

/**
 * Positions are integers, and the difference to the middle of the window is taken before they become
 * floating point numbers, which do not have enough digits for all of a large drawing. They have more
 * bits than integers do here, so that is done in two parts, of which the lower has 16 bits.
 */
const PRIMITIVE_VERTEX = `#version 300 es
  layout(location = 0) in uvec2 a;
  layout(location = 1) in uvec2 b;
  layout(location = 2) in uvec2 c;
  layout(location = 3) in int high;
  layout(location = 4) in float radius;
  layout(location = 5) in vec4 color;
  uniform ivec2 originHigh;
  uniform ivec2 originLow;
  uniform vec2 offset;
  uniform float scale;
  ${TO_CLIP}
  flat out vec4 paint;
  flat out float edge;
  flat out float len;
  out vec2 along;

  vec2 toPixels(uvec2 position, int index) {
    // Moving them up and down again repeats the sign.
    ivec2 top = ivec2(high << (28 - 8 * index), high << (24 - 8 * index)) >> 28;
    ivec2 far = top * 65536 + ivec2(position >> 16u) - originHigh;
    ivec2 near = ivec2(position & 0xffffu) - originLow;
    return (vec2(far) * 65536.0 + vec2(near)) * scale + offset;
  }

  void main() {
    float width = 2.0 * radius * scale;
    // What is thinner than a pixel is drawn that wide, but lighter. Lines without a width are not.
    float strength = width > 0.0 ? clamp(width, 0.4, 1.0) : 1.0;
    paint = vec4(color.rgb, 1) * color.a * strength;
    vec2 start = toPixels(a, 0), end = toPixels(b, 1);
    int corner = gl_VertexID;
    if (radius < 0.0) {
      edge = -1.0;
      len = 0.0;
      along = vec2(0);
      gl_Position = toClip(corner == 0 ? start : corner == 1 ? end : toPixels(c, 2));
      return;
    }
    edge = max(width, 1.0) / 2.0;
    // There is room for a smooth edge.
    float reach = edge + 1.0;
    vec2 line = end - start;
    len = length(line);
    vec2 direction = len > 0.0 ? line / len : vec2(1, 0);
    vec2 side = vec2(-direction.y, direction.x);
    along = vec2((corner & 1) == 0 ? -reach : len + reach, (corner & 2) == 0 ? -reach : reach);
    gl_Position = toClip(start + direction * along.x + side * along.y);
  }
`;

const PRIMITIVE_FRAGMENT = `#version 300 es
  precision highp float;
  flat in vec4 paint;
  flat in float edge;
  flat in float len;
  in vec2 along;
  out vec4 result;

  void main() {
    float cover = 1.0;
    if (edge >= 0.0) {
      float distance = length(vec2(along.x - clamp(along.x, 0.0, len), along.y));
      cover = clamp(edge - distance + 0.5, 0.0, 1.0);
    }
    result = paint * cover;
  }
`;

const IMAGE_VERTEX = `#version 300 es
  // In pixels.
  uniform vec2 corners[3];
  ${TO_CLIP}
  out vec2 place;

  void main() {
    place = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    vec2 start = corners[0], across = corners[1] - start, down = corners[2] - start;
    gl_Position = toClip(start + across * place.x + down * place.y);
  }
`;

const IMAGE_FRAGMENT = `#version 300 es
  precision highp float;
  uniform sampler2D image;
  uniform float opacity;
  in vec2 place;
  out vec4 result;

  void main() {
    result = texture(image, place) * opacity;
  }
`;

export interface Theme {
  /** What is around the page. */
  readonly background: Color;
  readonly page: Color;
  readonly pageEdge: Color;
}

interface Program {
  readonly program: WebGLProgram;
  uniform(name: string): WebGLUniformLocation | null;
}

/** What is lost when the browser takes the graphics hardware away. */
interface Resources {
  readonly primitives: Program;
  readonly images: Program;
  readonly buffer: WebGLBuffer;
  readonly primitiveArray: WebGLVertexArrayObject;
  readonly emptyArray: WebGLVertexArrayObject;
}

export class Renderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly theme: Theme;
  private readonly redraw: () => void;
  private resources: Resources | null;
  private scene: Scene | null = null;
  private drawing: Drawing | null = null;

  /** `null` until an image is decoded, and if it cannot be. */
  private textures = new Map<Image, WebGLTexture | null>();

  /** Images are decoded one after the other. Each can take a lot of memory. */
  private decoding: Promise<void> = Promise.resolve();

  /** `redraw` is called when something can be drawn that could not be before. */
  constructor(canvas: HTMLCanvasElement, theme: Theme, redraw: () => void) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true, depth: false });
    if (!gl) throw new Error("This browser cannot draw with WebGL2.");
    this.gl = gl;
    this.theme = theme;
    this.redraw = redraw;
    this.resources = createResources(gl);

    canvas.addEventListener("webglcontextlost", (event) => {
      // Otherwise it is never restored.
      event.preventDefault();
      this.resources = null;
      this.textures.clear();
    });
    canvas.addEventListener("webglcontextrestored", () => {
      this.resources = createResources(gl);
      this.upload();
      redraw();
    });
  }

  setScene(scene: Scene | null, size: PageStyle["size"]) {
    const { page: color, pageEdge: edge } = this.theme;
    this.scene = scene;
    this.drawing = scene && buildDrawing(scene, { size, color, edge });
    this.upload();
  }

  /** Draws what the camera sees, but not the layers with these names. */
  draw(camera: Camera, hidden: ReadonlySet<string>) {
    const { gl, resources, scene, drawing } = this;
    if (!resources) return;
    const [width, height] = [gl.drawingBufferWidth, gl.drawingBufferHeight];
    gl.viewport(0, 0, width, height);
    const [r, g, b] = this.theme.background;
    gl.clearColor(r / 255, g / 255, b / 255, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!scene || !drawing) return;

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    // The browser may draw a large canvas with fewer pixels than it has.
    const scale = (camera.scale * width) / camera.width;
    const [originX, originY] = [Math.round(camera.x), Math.round(camera.y)];
    const [highX, highY] = [Math.floor(originX / 65536), Math.floor(originY / 65536)];
    const { primitives, images } = resources;
    gl.useProgram(primitives.program);
    gl.uniform2i(primitives.uniform("originHigh"), highX, highY);
    gl.uniform2i(primitives.uniform("originLow"), originX - highX * 65536, originY - highY * 65536);
    gl.uniform2f(
      primitives.uniform("offset"),
      width / 2 + (originX - camera.x) * scale,
      height / 2 + (originY - camera.y) * scale,
    );
    gl.uniform1f(primitives.uniform("scale"), scale);
    gl.uniform2f(primitives.uniform("size"), width, height);
    gl.useProgram(images.program);
    gl.uniform2f(images.uniform("size"), width, height);
    const toPixels = (points: Points) =>
      points.map((value, index) =>
        index % 2 === 0
          ? (value - camera.x) * scale + width / 2
          : (value - camera.y) * scale + height / 2,
      );

    for (const batch of drawing.page) this.drawBatch(resources, scene, batch, toPixels);
    for (const [index, batches] of drawing.layers.entries()) {
      if (hidden.has(scene.layers[index]!.name)) continue;
      for (const batch of batches) this.drawBatch(resources, scene, batch, toPixels);
    }
    gl.bindVertexArray(null);
  }

  private drawBatch(
    { primitives, images, ...arrays }: Resources,
    scene: Scene,
    batch: Batch,
    toPixels: (points: Points) => number[],
  ) {
    const { gl } = this;
    if (batch.type === "primitives") {
      gl.useProgram(primitives.program);
      gl.bindVertexArray(arrays.primitiveArray);
      gl.bindBuffer(gl.ARRAY_BUFFER, arrays.buffer);
      setAttributes(gl, batch.start);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, batch.count);
      return;
    }
    const texture = this.textures.get(scene.images[batch.image]!);
    if (!texture) return;
    gl.useProgram(images.program);
    gl.bindVertexArray(arrays.emptyArray);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.uniform2fv(images.uniform("corners"), toPixels(batch.corners));
    gl.uniform1f(images.uniform("opacity"), batch.opacity);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private upload() {
    const { gl, resources, scene, drawing } = this;
    if (!resources) return;
    gl.bindBuffer(gl.ARRAY_BUFFER, resources.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, drawing?.primitives ?? new Uint8Array(), gl.STATIC_DRAW);

    const images = shownImages(scene?.images ?? []);
    for (const [image, texture] of this.textures) {
      if (images.has(image)) continue;
      gl.deleteTexture(texture);
      this.textures.delete(image);
    }
    for (const image of images) {
      if (this.textures.has(image)) continue;
      this.textures.set(image, null);
      this.decoding = this.decoding.then(() => this.loadTexture(image));
    }
  }

  private async loadTexture(image: Image) {
    const { gl, textures, resources } = this;
    // By now, another scene may be shown, or the graphics hardware be gone. If the scene was shown
    // again since, the image can already be there.
    const isWanted = () =>
      resources !== null && this.resources === resources && textures.get(image) === null;
    if (!isWanted()) return;
    let bitmap: ImageBitmap;
    try {
      const file = new Blob([image.data], { type: image.mediaType });
      bitmap = await createImageBitmap(file, { premultiplyAlpha: "premultiply" });
      const largest = gl.getParameter(gl.MAX_TEXTURE_SIZE) as number;
      const factor = largest / Math.max(bitmap.width, bitmap.height);
      if (factor < 1) {
        const [resizeWidth, resizeHeight] = [bitmap.width, bitmap.height].map((side) =>
          Math.max(1, Math.floor(side * factor)),
        ) as [number, number];
        const large = bitmap;
        try {
          bitmap = await createImageBitmap(large, { resizeWidth, resizeHeight });
        } finally {
          large.close();
        }
      }
    } catch {
      // The rest of the drawing is still of use.
      return;
    }
    if (isWanted()) {
      const texture = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      textures.set(image, texture);
      this.redraw();
    }
    bitmap.close();
  }
}

/** The images to show, which are as many as there is memory for. The rest of the drawing is of use. */
export function shownImages(images: readonly Image[]): Set<Image> {
  const shown = new Set<Image>();
  let left = MAX_IMAGE_PIXELS;
  for (const image of images) {
    const pixels = image.width * image.height;
    if (pixels > left || shown.has(image)) continue;
    left -= pixels;
    shown.add(image);
  }
  return shown;
}

function createResources(gl: WebGL2RenderingContext): Resources {
  const primitiveArray = gl.createVertexArray();
  gl.bindVertexArray(primitiveArray);
  for (let index = 0; index < 6; index++) {
    gl.enableVertexAttribArray(index);
    gl.vertexAttribDivisor(index, 1);
  }
  gl.bindVertexArray(null);
  return {
    primitives: createProgram(gl, PRIMITIVE_VERTEX, PRIMITIVE_FRAGMENT),
    images: createProgram(gl, IMAGE_VERTEX, IMAGE_FRAGMENT),
    buffer: gl.createBuffer(),
    primitiveArray,
    emptyArray: gl.createVertexArray(),
  };
}

/** WebGL2 cannot start at another instance than the first, so the attributes do. */
function setAttributes(gl: WebGL2RenderingContext, first: number) {
  const start = first * PRIMITIVE_BYTES;
  for (let point = 0; point < 3; point++) {
    gl.vertexAttribIPointer(point, 2, gl.UNSIGNED_INT, PRIMITIVE_BYTES, start + point * 8);
  }
  gl.vertexAttribIPointer(3, 1, gl.INT, PRIMITIVE_BYTES, start + 24);
  gl.vertexAttribPointer(4, 1, gl.FLOAT, false, PRIMITIVE_BYTES, start + 28);
  gl.vertexAttribPointer(5, 4, gl.UNSIGNED_BYTE, true, PRIMITIVE_BYTES, start + 32);
}

function createProgram(gl: WebGL2RenderingContext, vertex: string, fragment: string): Program {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, vertex],
    [gl.FRAGMENT_SHADER, fragment],
  ] as const) {
    const shader = gl.createShader(type);
    // Only if the hardware was just taken away.
    if (!shader) continue;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS) && !gl.isContextLost()) {
    throw new Error(`The drawing programs do not work here: ${gl.getProgramInfoLog(program)}`);
  }
  const uniforms = new Map<string, WebGLUniformLocation | null>();
  return {
    program,
    uniform(name) {
      let location = uniforms.get(name);
      if (location === undefined) {
        location = gl.getUniformLocation(program, name);
        uniforms.set(name, location);
      }
      return location;
    },
  };
}
