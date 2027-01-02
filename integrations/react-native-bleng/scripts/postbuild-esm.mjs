import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const distRoot = fileURLToPath(new URL("../dist", import.meta.url));

function resolveRelativeSpecifier(filePath, spec) {
  if (
    spec.endsWith(".js") ||
    spec.endsWith(".mjs") ||
    spec.endsWith(".cjs") ||
    spec.endsWith(".json")
  ) {
    return spec;
  }
  const candidate = resolve(dirname(filePath), spec);
  if (existsSync(candidate) && statSync(candidate).isDirectory()) {
    return `${spec}/index.js`;
  }
  return `${spec}.js`;
}

function walk(dir) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) {
      walk(full);
    } else if (name.endsWith(".js") || name.endsWith(".d.ts")) {
      const original = readFileSync(full, "utf8");
      const patched = original.replace(
        /((?:from|import)\s+["'])(\.\.?\/[^"']+?)(["'])/g,
        (_m, pre, spec, post) => `${pre}${resolveRelativeSpecifier(full, spec)}${post}`,
      );
      if (patched !== original) {
        writeFileSync(full, patched, "utf8");
      }
    }
  }
}

walk(distRoot);
writeFileSync(join(distRoot, "package.json"), '{\n  "type": "module"\n}\n', "utf8");
