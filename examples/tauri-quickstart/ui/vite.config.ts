import { astryxStylex } from "@astryxdesign/build/vite";
import react from "@vitejs/plugin-react";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";

const rootDir = fileURLToPath(new URL(".", import.meta.url));

/**
 * Carry Astryx's layer order from `index.html` into the emitted stylesheet.
 *
 * `astryxStylex` prepends `@layer reset, astryx-base, astryx-theme, product;` to `index.html`
 * as an inline `<style>`, and the window's CSP is `style-src 'self'` — an inline block is refused
 * at runtime. Stripping it alone would leave the order to be inferred from the order in which each
 * stylesheet first mentions a layer, which depends on `<link>` order, so the statement is
 * prepended to the entry stylesheet instead (a layer order statement is global, so the second
 * sheet Astryx writes — outside Rollup's bundle — is covered by it).
 *
 * It also refuses any other inline style, which the CSP would silently drop.
 */
function externalizeLayerStatement(): Plugin {
  return {
    name: "bleng-quickstart-externalize-layer-statement",
    enforce: "post",
    writeBundle(options, bundle) {
      const outDir = options.dir ?? resolve(rootDir, "dist");
      const htmlPath = resolve(outDir, "index.html");
      const html = readFileSync(htmlPath, "utf8");
      const inline = /<style>\s*(@layer[^<]*;)\s*<\/style>\s*/.exec(html);
      const stripped = html.replace(/<style>\s*@layer[^<]*<\/style>\s*/, "");
      if (/<style[\s>]/.test(stripped) || /\sstyle=/.test(stripped)) {
        throw new Error(
          `${htmlPath} still carries an inline style; the window CSP (style-src 'self') would drop it`,
        );
      }
      if (stripped !== html) {
        writeFileSync(htmlPath, stripped);
      }
      const order = inline?.[1];
      if (order === undefined) {
        throw new Error(
          `${htmlPath} carried no Astryx layer statement; the layer order is no longer pinned`,
        );
      }
      for (const asset of Object.values(bundle)) {
        if (asset.type !== "asset" || !asset.fileName.endsWith(".css")) {
          continue;
        }
        const file = resolve(outDir, asset.fileName);
        const css = readFileSync(file, "utf8");
        writeFileSync(file, `${order}\n${css}`);
      }
    },
  };
}

// React + Astryx is the standard for every front end in this repository (`frontends/README`), so
// the sample uses it too: what an integrator copies should be the shape the product ships.
//
// `@blengine/tauri` is aliased to its source, like the dashboard: this sample demonstrates
// the adapter in this checkout, so it must not install a published copy that could drift from
// `guest-js/`. Because `guest-js` lives outside this package, Node resolution cannot walk to this
// project's `node_modules`, which is why the plugin's only peer dependency is aliased too.
export default defineConfig({
  plugins: [
    // Astryx source build: splits StyleX output into `astryx-base` (library) and `product` layers,
    // and resolves `@astryxdesign/core` to its TypeScript source.
    ...astryxStylex({ rootDir }),
    react({
      // React Compiler: the compiler is not a dashboard-only assumption. `@vitejs/plugin-react` v6
      // drives it through oxc (`oxc-transform-react`), so the sample runs the same transform the
      // product would rather than a babel-only variant of it.
      compiler: true,
    }),
    externalizeLayerStatement(),
  ],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      "@blengine/tauri/commands": fileURLToPath(
        new URL("../../../integrations/tauri-plugin-bleng/guest-js/commands.ts", import.meta.url),
      ),
      "@blengine/tauri": fileURLToPath(
        new URL("../../../integrations/tauri-plugin-bleng/guest-js/index.ts", import.meta.url),
      ),

      "@tauri-apps/api": fileURLToPath(
        new URL("./node_modules/@tauri-apps/api", import.meta.url),
      ),
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    // The polyfill is an inline script; the CSP allows none.
    modulePreload: { polyfill: false },
    sourcemap: false,
  },
});
