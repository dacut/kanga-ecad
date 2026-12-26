/** Talks to the server. */

import {
  type ClientMessage,
  type ErrorInfo,
  INSTANCE_HEADER,
  PROTOCOL_VERSION,
  type Position,
  type ProjectEntry,
  type ProjectInfo,
  REVISION_HEADER,
  type ServerMessage,
  type SessionInfo,
  decodeUpdate,
} from "./protocol.ts";
import { type Scene, SceneError, changeScene, decodeScene } from "./scene.ts";

/** How long to wait before connecting again, in milliseconds. It doubles each time. */
const FIRST_DELAY = 500;
const LONGEST_DELAY = 10_000;

/**
 * How often to send something, in milliseconds. If the network goes away without a word, the
 * browser only finds out once what it sends does not arrive.
 */
const SIGN_OF_LIFE = 30_000;

/** How many sheets to keep, so that they are shown at once when the user goes back. */
const KEPT_SHEETS = 8;

/** The server refused, and said why. */
export class ServerError extends Error {
  override name = "ServerError";
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** The parts of the browser that this needs, which tests replace. */
export interface Network {
  fetch(path: string): Promise<Response>;
  connect(path: string): WebSocket;
}

const BROWSER: Network = {
  fetch: (path) => fetch(path),
  connect(path) {
    const url = new URL(path, location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    return new WebSocket(url);
  },
};

async function request(network: Network, path: string, parameters: Record<string, string> = {}) {
  const query = new URLSearchParams(parameters).toString();
  const response = await network.fetch(query ? `${path}?${query}` : path);
  if (response.ok) return response;
  const info = (await response.json().catch(() => null)) as ErrorInfo | null;
  throw new ServerError(response.status, info?.error ?? `The server answered ${response.status}.`);
}

/** Fails if the server is of another version. */
async function checkSession(network: Network) {
  const session = (await (await request(network, "/api/session")).json()) as SessionInfo;
  if (session.protocolVersion !== PROTOCOL_VERSION) {
    throw new Error("The server is of another version than this page. Load the page again.");
  }
}

export async function fetchProjects(network = BROWSER): Promise<ProjectEntry[]> {
  await checkSession(network);
  return (await (await request(network, "/api/projects")).json()) as ProjectEntry[];
}

/** What a {@link ProjectClient} tells its user. */
export interface ProjectEvents {
  /** Something about the project other than its drawings changed. */
  project(info: ProjectInfo): void;

  /**
   * There is something new to show for the sheet that was asked for: `null` if it is no longer in
   * the project.
   */
  sheet(id: string, scene: Scene | null): void;

  /** Whether changes arrive, and if they do not, why, unless that is not known yet. */
  connection(isLive: boolean, problem: string | null): void;

  /** The sheet that was asked for could not be loaded. */
  sheetProblem(id: string, problem: string): void;
}

interface KeptSheet {
  scene: Scene;
  position: Position;
}

/** Follows a project and one of its sheets, and connects again whenever that is needed. */
export class ProjectClient {
  private readonly path: string;
  private readonly events: ProjectEvents;
  private readonly network: Network;

  private info: ProjectInfo | null = null;
  /** The revision that the last request for the project is for. */
  private wantedInfo: Position | null = null;
  /** The connection for which the project is being requested. */
  private infoSocket: WebSocket | null = null;

  /** Those used last are at the end. */
  private readonly sheets = new Map<string, KeptSheet>();
  private current: string | null = null;
  private socket: WebSocket | null = null;
  private delay = FIRST_DELAY;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private signs: ReturnType<typeof setInterval> | undefined;
  private isClosed = false;

  /** Counts requests for sheets, as only the answer to the last one is of interest. */
  private request = 0;
  private isLoading = false;
  /** Whether to load the sheet once more if that fails. */
  private triesAgain = false;

  constructor(path: string, events: ProjectEvents, network = BROWSER) {
    this.path = path;
    this.events = events;
    this.network = network;
    events.connection(false, null);
    void this.connect();
  }

  /** Shows a sheet, and follows it instead of the one before. If it failed to load, tries again. */
  follow(id: string) {
    if (id === this.current) return this.retry();
    if (this.current !== null) this.send({ type: "unwatch", sheet: this.current });
    this.current = id;
    this.request++;
    this.isLoading = false;
    const kept = this.sheets.get(id);
    if (!kept) {
      void this.load(id);
      return;
    }
    this.keep(id, kept);
    this.events.sheet(id, kept.scene);
    this.watch();
  }

  /** Tries again to load the sheet that was asked for, if it is not there yet. */
  retry() {
    const { current } = this;
    if (current === null || this.sheets.has(current)) return;
    // The answer that is on its way may be from before whatever is the reason to try again.
    if (this.isLoading) this.triesAgain = true;
    else void this.load(current);
  }

  close() {
    this.isClosed = true;
    this.request++;
    clearTimeout(this.timer);
    clearInterval(this.signs);
    this.socket?.close();
  }

  private async connect() {
    try {
      await checkSession(this.network);
      // Unlike this, a WebSocket would not say why it failed.
      const info = await this.fetchInfo();
      if (this.isClosed) return;
      this.showInfo(info);
    } catch (error) {
      this.connectLater(messageOf(error));
      return;
    }

    const query = new URLSearchParams({ project: this.path });
    const socket = this.network.connect(`/api/live?${query}`);
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    socket.onopen = () => {
      if (this.isClosed) return socket.close();
      this.delay = FIRST_DELAY;
      this.events.connection(true, null);
      this.watch();
      this.retry();
      // To follow a sheet again from where it is changes nothing.
      this.signs = setInterval(() => this.watch(), SIGN_OF_LIFE);
    };
    socket.onmessage = ({ data }) => {
      if (this.isClosed) return;
      if (typeof data === "string") this.receive(JSON.parse(data) as ServerMessage);
      else this.change(data as ArrayBuffer);
    };
    socket.onclose = () => {
      this.socket = null;
      clearInterval(this.signs);
      this.connectLater("The connection to the server was lost.");
    };
  }

  private connectLater(problem: string) {
    if (this.isClosed) return;
    this.events.connection(false, problem);
    // Not all at the same time after the server was started again.
    this.timer = setTimeout(() => void this.connect(), this.delay * (0.75 + Math.random() / 2));
    this.delay = Math.min(this.delay * 2, LONGEST_DELAY);
  }

  private send(message: ClientMessage) {
    // If there is no connection, the next one starts with what is current then.
    if (this.socket?.readyState === 1) this.socket.send(JSON.stringify(message));
  }

  private watch() {
    const { current } = this;
    const kept = current === null ? undefined : this.sheets.get(current);
    if (current !== null && kept) this.send({ type: "watch", sheet: current, ...kept.position });
  }

  private receive(message: ServerMessage) {
    switch (message.type) {
      case "project": {
        const { instance, revision } = message;
        this.wantedInfo = { instance, revision };
        // The sheet can be back since the server said that it is gone.
        if (this.hasInfo(message)) this.retryListed();
        else void this.loadInfo();
        return;
      }
      case "reload":
        this.sheets.delete(message.sheet);
        if (message.sheet === this.current) void this.load(message.sheet);
        return;
      case "gone":
        this.sheets.delete(message.sheet);
        if (message.sheet !== this.current) return;
        // What is still being loaded is from before that.
        this.request++;
        this.isLoading = false;
        this.events.sheet(message.sheet, null);
        return;
    }
  }

  private async fetchInfo(): Promise<ProjectInfo> {
    const response = await request(this.network, "/api/project", { project: this.path });
    return (await response.json()) as ProjectInfo;
  }

  private hasInfo({ instance, revision }: Position): boolean {
    return this.info?.instance === instance && this.info.revision >= revision;
  }

  private showInfo(info: ProjectInfo) {
    // Answers can overtake each other.
    if (this.hasInfo(info)) return;
    this.info = info;
    this.events.project(info);
  }

  /** Requests the project, and again if it has changed by the time that the answer is there. */
  private async loadInfo() {
    const { socket } = this;
    if (this.infoSocket === socket) return;
    this.infoSocket = socket;
    // Another connection starts with what is current then.
    const isOutdated = () => this.isClosed || socket !== this.socket;
    try {
      while (this.wantedInfo && !this.hasInfo(this.wantedInfo)) {
        const wanted = this.wantedInfo;
        const info = await this.fetchInfo();
        if (isOutdated()) return;
        this.showInfo(info);
        // The answer is never from before the request, so asking again would not help.
        if (wanted === this.wantedInfo) break;
      }
      this.retryListed();
    } catch {
      // This also says why, if it is still so then.
      if (!isOutdated()) socket?.close();
    } finally {
      if (this.infoSocket === socket) this.infoSocket = null;
    }
  }

  /** Tries again to load the sheet if the project has it: it may be back, or it may work now. */
  private retryListed() {
    if (this.info?.sheets.some(({ id }) => id === this.current)) this.retry();
  }

  private change(message: ArrayBuffer) {
    const { sheet, from, revision, change } = decodeUpdate(message);
    const kept = this.sheets.get(sheet);
    // Changes can still arrive that were sent before the server heard that they are not wanted.
    if (!kept || revision <= kept.position.revision) return;
    try {
      if (from > kept.position.revision) throw new SceneError("a change is missing");
      const scene = changeScene(kept.scene, change);
      this.sheets.set(sheet, { scene, position: { ...kept.position, revision } });
      if (sheet === this.current) this.events.sheet(sheet, scene);
    } catch (error) {
      if (!(error instanceof SceneError)) throw error;
      this.sheets.delete(sheet);
      if (sheet === this.current) void this.load(sheet);
    }
  }

  private async load(id: string) {
    const number = ++this.request;
    this.isLoading = true;
    this.triesAgain = false;
    const isOutdated = () => number !== this.request;
    try {
      const parameters = { project: this.path, sheet: id };
      const response = await request(this.network, "/api/scene", parameters);
      const instance = response.headers.get(INSTANCE_HEADER) ?? "";
      const revision = Number(response.headers.get(REVISION_HEADER));
      const scene = decodeScene(new Uint8Array(await response.arrayBuffer()));
      if (isOutdated()) return;
      this.keep(id, { scene, position: { instance, revision } });
      this.events.sheet(id, scene);
      this.watch();
    } catch (error) {
      // After the connection was lost, this is tried again once there is another.
      if (isOutdated()) return;
      if (this.triesAgain) void this.load(id);
      else this.events.sheetProblem(id, messageOf(error));
    } finally {
      if (!isOutdated()) this.isLoading = false;
    }
  }

  private keep(id: string, sheet: KeptSheet) {
    this.sheets.delete(id);
    this.sheets.set(id, sheet);
    const [oldest] = this.sheets.keys();
    if (this.sheets.size > KEPT_SHEETS && oldest !== undefined) this.sheets.delete(oldest);
  }
}

export function messageOf(error: unknown): string {
  // What `fetch` says is different in each browser, and of no use to people.
  if (error instanceof TypeError) return "The server cannot be reached.";
  return error instanceof Error ? error.message : String(error);
}
