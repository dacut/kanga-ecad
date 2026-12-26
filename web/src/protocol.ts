/** What the server and its viewers send each other. See `crates/kanga-protocol/src/lib.rs`. */

/** The only version of the protocol that this speaks. */
export const PROTOCOL_VERSION = 1;

export const INSTANCE_HEADER = "kanga-instance";
export const REVISION_HEADER = "kanga-revision";

export interface SessionInfo {
  readonly protocolVersion: number;
  /** There can be some that this does not know. */
  readonly permissions: readonly string[];
}

export interface ErrorInfo {
  readonly error: string;
}

export interface ProjectEntry {
  readonly path: string;
  readonly name: string;
}

/** A revision of a project. The number only means something together with the instance. */
export interface Position {
  readonly instance: string;
  readonly revision: number;
}

export interface ProjectInfo extends Position {
  readonly name: string;
  /** Why the project could not be loaded when it last changed. All else is from before that. */
  readonly error: string | null;
  readonly problems: readonly string[];
  readonly sheets: readonly SheetInfo[];
}

export interface SheetInfo {
  readonly id: string;
  readonly name: string;
  readonly page: string;
  readonly file: string;
  readonly parent: string | null;
  /** The width and height of the page in millimeters. */
  readonly size: readonly [number, number] | null;
}

export type ClientMessage =
  | ({ readonly type: "watch"; readonly sheet: string } & Position)
  | { readonly type: "unwatch"; readonly sheet: string };

export type ServerMessage =
  /** Something about the project, other than its scenes, last changed in this revision. */
  | ({ readonly type: "project" } & Position)
  | { readonly type: "reload"; readonly sheet: string }
  | { readonly type: "gone"; readonly sheet: string };

/** A change to the scene of a sheet, which fits it from one revision on, until another. */
export interface SceneUpdate {
  readonly sheet: string;
  readonly from: number;
  readonly revision: number;
  readonly change: Uint8Array;
}

export function decodeUpdate(message: ArrayBuffer): SceneUpdate {
  const length = new DataView(message).getUint32(0, true);
  const header = new TextDecoder().decode(new Uint8Array(message, 4, length));
  const change = new Uint8Array(message, 4 + length);
  return { ...(JSON.parse(header) as Omit<SceneUpdate, "change">), change };
}
