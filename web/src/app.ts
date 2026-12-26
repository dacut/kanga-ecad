/** The page: a list of projects, or one of them. */

import { ProjectClient, fetchProjects, messageOf } from "./client.ts";
import type { ProjectInfo, SheetInfo } from "./protocol.ts";
import type { Scene } from "./scene.ts";
import { Viewer } from "./viewer.ts";

const TITLE = "kanga-ecad";

type Child = Node | string;

/** Text goes in as text, whatever is in it. */
function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  properties: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const created = Object.assign(document.createElement(tag), properties);
  created.append(...children);
  return created;
}

/** The address of a project, or of one of its sheets. */
function address(project: string, sheet?: string): string {
  const parameters = new URLSearchParams({ project });
  if (sheet !== undefined) parameters.set("sheet", sheet);
  return `?${parameters}`;
}

async function showProjects() {
  document.title = TITLE;
  const main = element("main", { className: "projects" }, element("h1", {}, "Projects"));
  document.body.replaceChildren(main);
  try {
    const projects = await fetchProjects();
    const items = projects.map(({ name, path }) => {
      const link = element("a", { href: address(path) }, name, element("small", {}, path));
      return element("li", {}, link);
    });
    main.append(
      items.length > 0
        ? element("ul", {}, ...items)
        : element("p", {}, "There are no KiCad projects in this directory."),
    );
  } catch (error) {
    const again = element("button", { onclick: () => void showProjects() }, "Try again");
    main.append(element("p", { role: "alert" }, messageOf(error)), again);
  }
}

class ProjectPage {
  private readonly project: string;
  private readonly client: ProjectClient;
  private readonly viewer: Viewer;

  private info: ProjectInfo | null = null;
  /** The sheet that the user asked for. */
  private sheet: string | null;
  /** The sheet that is drawn. */
  private shown: string | null = null;
  private scene: Scene | null = null;
  private readonly hidden = new Set<string>();

  private readonly name = element("h1");
  private readonly connection = element("span", { className: "connection", role: "status" });
  private readonly connectionProblem = element("p", { hidden: true });
  private readonly projectError = element("p", { hidden: true });
  private readonly problemCount = element("summary");
  private readonly problemList = element("ul");
  private readonly problems = element(
    "details",
    { hidden: true },
    this.problemCount,
    this.problemList,
  );
  private readonly sheets = element("ul", { className: "sheets" });
  private readonly layerList = element("div");
  /** The layers in the list, as JSON. */
  private listedLayers = "[]";
  private readonly layers = element(
    "details",
    { className: "layers", hidden: true, open: !matchMedia("(max-width: 40rem)").matches },
    element("summary", {}, element("h2", {}, "Layers")),
    this.layerList,
  );
  private readonly message = element("div", { className: "message", role: "status" });

  constructor(project: string, sheet: string | null) {
    this.project = project;
    this.sheet = sheet;
    const drawing = element("div", { className: "drawing" });
    const button = (label: string, title: string, onclick: () => void) => {
      const created = element("button", { type: "button", title, onclick }, label);
      created.setAttribute("aria-label", title);
      return created;
    };
    const sheets = element(
      "nav",
      { ariaLabel: "Sheets" },
      element("h2", {}, "Sheets"),
      this.sheets,
    );
    const page = element(
      "div",
      { className: "project" },
      element(
        "header",
        {},
        element("a", { href: "?" }, "Projects"),
        this.name,
        this.connection,
        button("−", "Zoom out", () => this.viewer.zoom(1 / 1.25)),
        button("+", "Zoom in", () => this.viewer.zoom(1.25)),
        button("Fit", "Show all of the sheet", () => this.viewer.fit()),
      ),
      element(
        "div",
        { className: "notices" },
        this.connectionProblem,
        this.projectError,
        this.problems,
      ),
      element("aside", {}, sheets, this.layers),
      element("main", {}, drawing, this.message),
    );
    document.body.replaceChildren(page);
    this.say("Opening the project…");

    this.sheets.addEventListener("click", (event) => this.onSheetClick(event));
    addEventListener("popstate", () => {
      const parameters = new URLSearchParams(location.search);
      if (parameters.get("project") !== project) location.reload();
      else this.select(parameters.get("sheet"));
    });

    this.viewer = new Viewer(drawing);
    this.client = new ProjectClient(project, {
      project: (info) => this.onProject(info),
      sheet: (id, scene) => this.onSheet(id, scene),
      connection: (isLive, problem) => this.onConnection(isLive, problem),
      sheetProblem: (id, problem) => {
        if (id === this.sheet) this.say(problem, () => this.client.retry());
      },
    });
  }

  /** Covers the drawing with a message, or shows the drawing. */
  private say(text: string | null, retry?: () => void) {
    this.message.hidden = text === null;
    this.message.replaceChildren(element("p", {}, text ?? ""));
    if (retry) this.message.append(element("button", { onclick: retry }, "Try again"));
  }

  private onConnection(isLive: boolean, problem: string | null) {
    this.connection.textContent = isLive ? "Live" : problem ? "Not connected" : "Connecting";
    this.connection.classList.toggle("live", isLive);
    this.connectionProblem.hidden = problem === null;
    this.connectionProblem.textContent = problem && `${problem} Trying again.`;
    if (problem && !this.info) this.say("The project is not open.");
  }

  private onProject(info: ProjectInfo) {
    this.info = info;
    this.name.textContent = info.name;
    this.projectError.hidden = info.error === null;
    this.projectError.textContent =
      info.error &&
      `The project changed but could not be loaded, so this is from before: ${info.error}`;
    const count = info.problems.length;
    this.problems.hidden = count === 0;
    this.problemCount.textContent = count === 1 ? "1 problem" : `${count} problems`;
    this.problemList.replaceChildren(...info.problems.map((text) => element("li", {}, text)));
    this.listSheets();
    this.select(this.sheet);
  }

  private listSheets() {
    const { info, project } = this;
    // Keep the keyboard where it is.
    const focused = document.activeElement?.closest<HTMLElement>("[data-sheet]")?.dataset["sheet"];
    const children = Map.groupBy(info?.sheets ?? [], (sheet) => sheet.parent);
    const entry = ({ id, name, page }: SheetInfo): HTMLLIElement => {
      const link = element(
        "a",
        { href: address(project, id) },
        element("span", { className: "page" }, page),
        element("span", { className: "name" }, name),
      );
      link.dataset["sheet"] = id;
      const inside = children.get(id);
      return element("li", {}, link, ...(inside ? [element("ul", {}, ...inside.map(entry))] : []));
    };
    this.sheets.replaceChildren(...(children.get(null) ?? []).map(entry));
    for (const link of this.sheetLinks()) {
      if (link.dataset["sheet"] === focused) link.focus({ preventScroll: true });
    }
  }

  private sheetLinks(): NodeListOf<HTMLAnchorElement> {
    return this.sheets.querySelectorAll("a[data-sheet]");
  }

  private onSheetClick(event: MouseEvent) {
    const link = (event.target as Element).closest<HTMLAnchorElement>("a[data-sheet]");
    // The browser opens other tabs and windows itself.
    if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    if (link.dataset["sheet"] === this.sheet) return;
    history.pushState(null, "", link.href);
    this.select(link.dataset["sheet"]!);
  }

  /** Shows a sheet, or the first one. */
  private select(id: string | null) {
    const sheets = this.info?.sheets ?? [];
    this.sheet = id ?? sheets[0]?.id ?? null;
    const sheet = sheets.find(({ id }) => id === this.sheet);
    for (const link of this.sheetLinks()) {
      if (link.dataset["sheet"] === this.sheet) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    document.title = [sheet?.name, this.info?.name, TITLE].filter(Boolean).join(" – ");
    if (this.sheet === null) {
      this.say("There are no sheets in this project.");
    } else if (!sheet) {
      this.say("This sheet is not in the project.");
    } else {
      this.viewer.label = `Schematic sheet ${sheet.name}`;
      this.say(this.shown === sheet.id ? null : "Loading the sheet…");
      this.client.follow(sheet.id);
      // Its size may be another now.
      if (this.shown === sheet.id) this.viewer.update(this.drawn());
    }
  }

  private onSheet(id: string, scene: Scene | null) {
    this.scene = scene;
    // The user can have asked for one that does not exist, which the client does not know of.
    const isWanted = id === this.sheet;
    if (!scene) {
      this.shown = null;
      if (isWanted) this.say("This sheet is no longer in the project.");
      return;
    }
    if (isWanted) this.say(null);
    if (this.shown === id) {
      this.viewer.update(this.drawn());
    } else {
      this.shown = id;
      this.viewer.show(this.drawn());
    }
    this.listLayers(scene);
  }

  private drawn() {
    const size = this.info?.sheets.find(({ id }) => id === this.shown)?.size ?? null;
    return this.scene && { scene: this.scene, size };
  }

  /** Lists the layers that have something on them, the one in front first. */
  private listLayers({ layers, items }: Scene) {
    const used = new Set(items.flatMap(({ shapes }) => shapes.map(({ layer }) => layer)));
    const shown = layers.filter((_, index) => used.has(index)).reverse();
    // Changes mostly leave the layers as they are.
    const listed = JSON.stringify(shown);
    if (listed === this.listedLayers) return;
    this.listedLayers = listed;
    const entries = shown.map(({ name, color: [r, g, b, a] }) => {
      const box = element("input", { type: "checkbox", checked: !this.hidden.has(name) });
      box.addEventListener("change", () => {
        if (box.checked) this.hidden.delete(name);
        else this.hidden.add(name);
        this.viewer.hideLayers(this.hidden);
      });
      const color = element("span", { className: "color" });
      color.style.background = `rgb(${r} ${g} ${b} / ${a / 255})`;
      return element("label", {}, box, color, name);
    });
    this.layerList.replaceChildren(...entries);
    this.layers.hidden = entries.length === 0;
  }
}

const parameters = new URLSearchParams(location.search);
const project = parameters.get("project");
if (project === null) {
  void showProjects();
} else {
  try {
    new ProjectPage(project, parameters.get("sheet"));
  } catch (error) {
    // Such as when the browser has no WebGL2.
    const text = element("p", { role: "alert" }, messageOf(error));
    document.body.replaceChildren(element("main", { className: "projects" }, text));
  }
}
