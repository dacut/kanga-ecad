/** Puts the page into `dist`, ready to be served. */

import { cpSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { build } from "esbuild";

process.chdir(import.meta.dirname);
rmSync("dist", { force: true, recursive: true });
await build({
  entryPoints: ["src/app.ts"],
  bundle: true,
  format: "esm",
  legalComments: "none",
  logLevel: "warning",
  minify: true,
  outdir: "dist",
  sourcemap: true,
  target: ["chrome123", "firefox120", "safari17.5"],
});
for (const file of ["icon.svg", "index.html", "style.css"]) cpSync(`src/${file}`, `dist/${file}`);

// Their licenses ask for this.
const { dependencies } = JSON.parse(readFileSync("package.json", "utf8")) as {
  dependencies: Record<string, string>;
};
const licenses = Object.entries(dependencies).map(
  ([name, version]) =>
    `${name} ${version}\n\n${readFileSync(`node_modules/${name}/LICENSE`, "utf8")}`,
);
writeFileSync("dist/licenses.txt", licenses.join("\n\n"));
