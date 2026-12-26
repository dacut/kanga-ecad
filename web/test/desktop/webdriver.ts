/** As much of WebDriver (https://www.w3.org/TR/webdriver2/) as the test of the application needs. */

import { type ChildProcess, spawn } from "node:child_process";

/** What WebDriver calls an element in JSON. */
const ELEMENT = "element-6066-11e4-a52e-4f735466cecf";

/** An application whose webview is WebKitGTK, run by WebKit's driver. */
export class Application {
  private readonly driver: ChildProcess;
  private readonly session: string;

  private constructor(driver: ChildProcess, session: string) {
    this.driver = driver;
    this.session = session;
  }

  static async start(driverPath: string, port: number, binary: string, args: string[]) {
    const driver = spawn(driverPath, [`--port=${port}`, "--host=127.0.0.1"], {
      // Tauri only lets itself be driven with this.
      env: { ...process.env, TAURI_WEBVIEW_AUTOMATION: "true" },
      // WebKit's processes can outlive the driver. With the output of the test, they would keep
      // whoever reads that waiting, so they get a pipe of their own, and a group to end them all.
      detached: true,
      stdio: ["ignore", "ignore", "pipe"],
    });
    driver.stderr!.on("data", (text) => process.stderr.write(text));
    const failed = new Promise<never>((_, reject) => {
      driver.once("error", reject);
      driver.once("exit", (code) => reject(new Error(`the driver ended with ${code}`)));
    });
    // It also ends when the test does, which nobody waits for.
    failed.catch(() => {});
    const address = `http://127.0.0.1:${port}`;
    try {
      await Promise.race([failed, isReady(address)]);
      const options = { "webkitgtk:browserOptions": { binary, args } };
      const capabilities = { alwaysMatch: options };
      const created = send("POST", `${address}/session`, { capabilities });
      const { sessionId } = (await Promise.race([failed, created])) as { sessionId: string };
      return new Application(driver, `${address}/session/${sessionId}`);
    } catch (error) {
      end(driver);
      throw error;
    }
  }

  async stop() {
    try {
      await send("DELETE", this.session);
    } finally {
      end(this.driver);
    }
  }

  /** Runs a function in the page, and waits for what it returns. It cannot use anything outside. */
  async run<A extends unknown[], R>(
    code: (...args: A) => R | Promise<R>,
    ...args: A
  ): Promise<Awaited<R>> {
    const script = `const done = arguments[arguments.length - 1];
      Promise.resolve((${code})(...Array.from(arguments).slice(0, -1)))
        .then((value) => done({ value }), (error) => done({ error: String(error) }));`;
    const result = await send("POST", `${this.session}/execute/async`, { script, args });
    const { value, error } = result as { value: Awaited<R>; error?: string };
    if (error !== undefined) throw new Error(error);
    return value;
  }

  /** Clicks on an element, given by a CSS selector. */
  async click(selector: string) {
    const using = { using: "css selector", value: selector };
    const found = (await send("POST", `${this.session}/element`, using)) as Record<string, string>;
    await send("POST", `${this.session}/element/${found[ELEMENT]}/click`, {});
  }

  /** Drags the mouse between places in the page. */
  async drag(from: readonly [number, number], to: readonly [number, number]) {
    const move = ([x, y]: readonly [number, number], duration: number) => ({
      type: "pointerMove",
      duration,
      x: Math.round(x),
      y: Math.round(y),
    });
    const mouse = {
      type: "pointer",
      id: "mouse",
      parameters: { pointerType: "mouse" },
      actions: [
        move(from, 0),
        { type: "pointerDown", button: 0 },
        move(to, 200),
        { type: "pointerUp", button: 0 },
      ],
    };
    await send("POST", `${this.session}/actions`, { actions: [mouse] });
  }
}

/** Ends the driver, and everything it started. */
function end(driver: ChildProcess) {
  driver.stderr!.destroy();
  // It has none if it could not be started.
  if (driver.pid === undefined) return;
  try {
    process.kill(-driver.pid, "SIGKILL");
  } catch (error) {
    // All of them may have ended already.
    if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
  }
}

async function send(method: string, url: string, body?: unknown): Promise<unknown> {
  const response = await fetch(url, {
    method,
    body: body === undefined ? null : JSON.stringify(body),
    headers: { "content-type": "application/json" },
    signal: AbortSignal.timeout(60_000),
  });
  const { value } = (await response.json()) as { value: unknown };
  if (!response.ok) throw new Error(`${method} ${url}: ${JSON.stringify(value)}`);
  return value;
}

async function isReady(address: string) {
  for (let tries = 0; ; tries++) {
    try {
      await send("GET", `${address}/status`);
      return;
    } catch (error) {
      if (tries === 50) throw error;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  }
}
