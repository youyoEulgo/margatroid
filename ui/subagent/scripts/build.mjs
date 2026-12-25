import { existsSync, lstatSync } from "node:fs";
import { mkdir, rename, symlink, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const output = join(root, "dist");
const dependencies = join(root, "node_modules");

// The subagent UI shares the platform protocol, stores and dependencies. Link the
// existing install instead of duplicating Vue/Pinia and diverging at runtime.
if (!existsSync(dependencies))
  await symlink("../margatroid/node_modules", dependencies, "dir");
if (
  !lstatSync(dependencies).isSymbolicLink() &&
  !existsSync(join(dependencies, "vite"))
)
  throw new Error("ui/subagent/node_modules must contain the ui dependencies");

// Keep intermediate chunks in memory. Only publish the complete, self-contained page.
const { build } = await import(Bun.resolveSync("vite", resolve(root, "../margatroid")));
const result = await build({ root, build: { write: false } });
const assets = new Map(result.output.map((file) => [file.fileName, file]));
function content(path) {
  const file = assets.get(path.replace(/^\//, ""));
  if (!file) throw new Error(`Missing UI build output: ${path}`);
  return file.type === "chunk" ? file.code : Buffer.from(file.source).toString();
}
let html = content("index.html");
const inline = (src) => {
  const text = content(src);
  return src.endsWith(".css")
    ? `<style>${text}</style>`
    : `<script type="module">${text.replaceAll("</script", "<\\/script")}</script>`;
};

for (const match of html.matchAll(/<link[^>]+rel="modulepreload"[^>]*>/g))
  html = html.replace(match[0], "");
for (const match of html.matchAll(
  /<script[^>]*src="([^"]+)"[^>]*><\/script>/g,
)) {
  const value = inline(match[1]);
  html = html.replace(match[0], () => value);
}
for (const match of html.matchAll(
  /<link[^>]+rel="stylesheet"[^>]*href="([^"]+)"[^>]*>/g,
)) {
  const value = inline(match[1]);
  html = html.replace(match[0], () => value);
}

if (/<script[^>]*src=|<link[^>]+rel="stylesheet"/.test(html))
  throw new Error("Driver UI still references external assets");
await mkdir(output, { recursive: true });
const target = join(output, "index.html");
const temporary = `${target}.${process.pid}.tmp`;
await writeFile(temporary, html, { flag: "wx" });
await rename(temporary, target);
console.log(`UI written: ${target} (${Buffer.byteLength(html)} bytes)`);
