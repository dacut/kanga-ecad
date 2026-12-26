import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { type TestContext, test } from "node:test";
import { type Network, ProjectClient, fetchProjects } from "../src/client.ts";
import type { ClientMessage, ProjectInfo, ServerMessage } from "../src/protocol.ts";
import type { Scene } from "../src/scene.ts";

function example(name: string): Uint8Array<ArrayBuffer> {
  const file = new URL(`../../crates/kanga-scene/tests/examples/${name}.hex`, import.meta.url);
  return new Uint8Array(Buffer.from(readFileSync(file, "utf8").replaceAll(/\s/g, ""), "hex"));
}

const PROJECT = "demo/demo.kicad_pro";

function info(revision: number, ...ids: string[]): ProjectInfo {
  const sheets = ids.map((id) => ({
    id,
    name: id,
    page: "1",
    file: id,
    parent: null,
    size: null,
  }));
  return { instance: "i", revision, name: "demo", error: null, problems: [], sheets };
}

class FakeSocket {
  readyState = 0;
  binaryType = "";
  readonly sent: ClientMessage[] = [];
  onopen = () => {};
  onclose = () => {};
  onmessage = (_: { data: string | ArrayBuffer }) => {};

  open() {
    this.readyState = 1;
    this.onopen();
  }
  send(text: string) {
    this.sent.push(JSON.parse(text) as ClientMessage);
  }
  /** Says that the project has changed. */
  announce(revision: number) {
    this.tell({ type: "project", instance: "i", revision });
  }
  tell(message: ServerMessage) {
    this.onmessage({ data: JSON.stringify(message) });
  }
  update(sheet: string, from: number, revision: number, change = example("change")) {
    const header = new TextEncoder().encode(JSON.stringify({ sheet, from, revision }));
    const message = new Uint8Array([header.length, 0, 0, 0, ...header, ...change]);
    this.onmessage({ data: message.buffer });
  }
  close() {
    this.readyState = 3;
    this.onclose();
  }
}

/** A server whose answers tests can change, and what it was asked. */
class FakeServer implements Network {
  version = 1;
  isDown = false;
  project = info(1, "a", "b");
  revision = 1;
  sceneError: string | null = null;
  readonly requests: string[] = [];
  readonly sockets: FakeSocket[] = [];

  async fetch(path: string): Promise<Response> {
    this.requests.push(path);
    if (this.isDown) throw new TypeError("fetch failed");
    if (path === "/api/session") {
      return Response.json({ protocolVersion: this.version, permissions: ["view"] });
    }
    if (path.startsWith("/api/projects")) return Response.json([{ path: PROJECT, name: "demo" }]);
    if (path.startsWith("/api/project?")) return Response.json(this.project);
    if (this.sceneError) return Response.json({ error: this.sceneError }, { status: 503 });
    const headers = { "kanga-instance": "i", "kanga-revision": String(this.revision) };
    return new Response(example("before"), { headers });
  }
  connect(): WebSocket {
    const socket = new FakeSocket();
    this.sockets.push(socket);
    return socket as unknown as WebSocket;
  }
  get socket(): FakeSocket {
    return this.sockets.at(-1)!;
  }
  scenes(): number {
    return this.requests.filter((path) => path.startsWith("/api/scene")).length;
  }
  projects(): number {
    return this.requests.filter((path) => path.startsWith("/api/project?")).length;
  }
}

/** Lets everything happen that does not wait for the clock. */
async function settle() {
  for (let turn = 0; turn < 5; turn++) await new Promise((resolve) => setImmediate(resolve));
}

interface Seen {
  projects: number;
  sheets: [string, Scene | null][];
  connections: [boolean, string | null][];
  problems: string[];
}

function start(context: TestContext, server: FakeServer) {
  context.mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  const seen: Seen = { projects: 0, sheets: [], connections: [], problems: [] };
  const events = {
    project: () => void seen.projects++,
    sheet: (id: string, scene: Scene | null) => void seen.sheets.push([id, scene]),
    connection: (isLive: boolean, problem: string | null) =>
      void seen.connections.push([isLive, problem]),
    sheetProblem: (_: string, problem: string) => void seen.problems.push(problem),
  };
  return { client: new ProjectClient(PROJECT, events, server), seen };
}

const watch = (sheet: string, revision: number) => ({
  type: "watch",
  sheet,
  instance: "i",
  revision,
});

test("a sheet is loaded, watched, and changed", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  assert.deepEqual(server.socket.sent, [watch("a", 1)]);
  assert.deepEqual(seen.connections, [
    [false, null],
    [true, null],
  ]);

  server.socket.update("a", 1, 3);
  assert.deepEqual(
    seen.sheets.map(([id, scene]) => [id, scene?.images.length]),
    [
      ["a", 2],
      ["a", 3],
    ],
  );
  // One that it already has.
  server.socket.update("a", 1, 3);
  assert.equal(seen.sheets.length, 2);
  assert.equal(server.scenes(), 1);
});

test("a sheet that was left is watched from where it was", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  client.follow("b");
  await settle();
  client.follow("a");
  assert.deepEqual(server.socket.sent, [
    watch("a", 1),
    { type: "unwatch", sheet: "a" },
    watch("b", 1),
    { type: "unwatch", sheet: "b" },
    watch("a", 1),
  ]);
  assert.deepEqual(
    seen.sheets.map(([id]) => id),
    ["a", "b", "a"],
  );
  assert.equal(server.scenes(), 2);
});

test("only the last sheet asked for is shown", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  client.follow("b");
  await settle();
  assert.deepEqual(
    seen.sheets.map(([id]) => id),
    ["b"],
  );
});

test("a sheet is loaded again if changes are missing", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();

  server.revision = 5;
  server.socket.tell({ type: "reload", sheet: "a" });
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 5));

  server.revision = 9;
  server.socket.update("a", 7, 8);
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 9));

  server.revision = 11;
  server.socket.update("a", 9, 10, new Uint8Array([1]));
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 11));
  assert.equal(seen.sheets.length, 4);
});

test("a sheet can go and come back", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.project = info(2, "b");
  server.socket.announce(2);
  server.socket.tell({ type: "gone", sheet: "a" });
  await settle();
  assert.deepEqual(seen.sheets.at(-1), ["a", null]);
  assert.equal(server.scenes(), 1);

  server.project = info(3, "a", "b");
  server.socket.announce(3);
  await settle();
  assert.equal(seen.sheets.at(-1)?.[1]?.images.length, 2);
  assert.equal(seen.projects, 3);

  // It goes, and is back before the project was requested.
  server.project = info(5, "a", "b");
  server.socket.announce(4);
  await settle();
  server.socket.tell({ type: "gone", sheet: "a" });
  server.socket.announce(5);
  await settle();
  assert.equal(seen.sheets.at(-1)?.[1]?.images.length, 2);
  assert.equal(seen.projects, 4);
});

test("a sheet that is gone does not come back from an older answer", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  const watched = server.socket.sent.length;
  server.socket.tell({ type: "reload", sheet: "a" });
  server.socket.tell({ type: "gone", sheet: "a" });
  await settle();
  assert.equal(server.scenes(), 2);
  assert.deepEqual(seen.sheets.at(-1), ["a", null]);
  assert.equal(server.socket.sent.length, watched);

  // It is not still waiting for that answer.
  client.retry();
  await settle();
  assert.equal(seen.sheets.at(-1)?.[1]?.images.length, 2);
});

test("a sheet is loaded once more if there was a reason to while it was loaded", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  await settle();
  server.socket.open();
  // The first request fails, and the sheet is back by the second.
  const { fetch } = server;
  let failures = 1;
  server.fetch = async (path) => {
    const response = await fetch.call(server, path);
    if (!path.startsWith("/api/scene") || failures-- <= 0) return response;
    return Response.json({ error: "gone" }, { status: 404 });
  };
  client.follow("b");
  server.socket.announce(1);
  await settle();
  assert.deepEqual(seen.problems, []);
  assert.deepEqual(server.socket.sent.at(-1), watch("b", 1));

  // Without a reason, or if it fails again, that is what the user is told.
  server.sceneError = "busy";
  server.socket.tell({ type: "reload", sheet: "b" });
  await settle();
  assert.deepEqual(seen.problems, ["busy"]);
  const before = server.scenes();
  server.socket.tell({ type: "reload", sheet: "b" });
  client.retry();
  client.retry();
  await settle();
  assert.equal(server.scenes(), before + 2);
  assert.deepEqual(seen.problems, ["busy", "busy"]);

  // To ask for the same sheet again is a reason as well.
  server.sceneError = null;
  client.follow("b");
  await settle();
  assert.equal(server.scenes(), before + 3);
  assert.equal(seen.sheets.at(-1)?.[0], "b");
});

test("a project is only requested if it changed", async (context) => {
  const server = new FakeServer();
  const { seen } = start(context, server);
  await settle();
  const { socket } = server;
  socket.open();
  socket.announce(1);
  await settle();
  assert.equal(server.projects(), 1);

  // The second change comes before the answer about the first.
  server.project = info(2, "a");
  socket.announce(2);
  server.project = info(3, "a");
  socket.announce(3);
  await settle();
  assert.deepEqual([server.projects(), seen.projects], [3, 3]);

  // One answer can do for both.
  server.project = info(5, "a");
  socket.announce(4);
  socket.announce(5);
  await settle();
  assert.deepEqual([server.projects(), seen.projects], [4, 4]);

  // The next connection starts over.
  server.isDown = true;
  socket.announce(6);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, "The connection to the server was lost."]);
  server.isDown = false;
  server.project = info(6, "a");
  context.mock.timers.tick(625);
  await settle();
  assert.equal(server.sockets.length, 2);
  assert.equal(seen.projects, 5);
});

test("a lost connection is made again", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.socket.update("a", 1, 3);

  server.isDown = true;
  server.socket.close();
  assert.equal(seen.connections.at(-1)?.[0], false);
  // Each time it waits longer.
  for (const delay of [625, 1_250]) {
    context.mock.timers.tick(delay);
    await settle();
  }
  assert.deepEqual(seen.connections.at(-1), [false, "The server cannot be reached."]);
  assert.equal(server.sockets.length, 1);

  server.isDown = false;
  context.mock.timers.tick(2_500);
  await settle();
  server.socket.open();
  assert.equal(server.sockets.length, 2);
  assert.deepEqual(server.socket.sent, [watch("a", 3)]);
  assert.equal(server.scenes(), 1);

  client.close();
  context.mock.timers.tick(60_000);
  await settle();
  assert.equal(server.sockets.length, 2);
});

test("problems are told", async (context) => {
  const server = new FakeServer();
  server.sceneError = "the server is busy";
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  assert.deepEqual(seen.problems, ["the server is busy"]);
  server.sceneError = null;
  client.retry();
  client.retry();
  await settle();
  assert.equal(seen.sheets.length, 1);
  assert.equal(server.scenes(), 2);

  assert.deepEqual(await fetchProjects(server), [{ path: PROJECT, name: "demo" }]);
  server.version = 2;
  await assert.rejects(fetchProjects(server), /another version/);
});

test("a quiet connection is used now and then, so that its loss is noticed", async (context) => {
  const server = new FakeServer();
  const { client } = start(context, server);
  client.follow("a");
  await settle();
  const { socket } = server;
  socket.open();
  socket.update("a", 1, 3);
  context.mock.timers.tick(30_000);
  assert.deepEqual(socket.sent, [watch("a", 1), watch("a", 3)]);

  socket.close();
  context.mock.timers.tick(60_000);
  assert.equal(socket.sent.length, 2);
  await settle();
  server.socket.open();
  client.close();
  context.mock.timers.tick(60_000);
  assert.deepEqual(server.socket.sent, [watch("a", 3)]);
});
