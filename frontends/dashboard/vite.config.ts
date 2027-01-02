import { astryxStylex } from "@astryxdesign/build/vite";
import react from "@vitejs/plugin-react";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { resolve } from "node:path";
import { defineConfig, type Plugin } from "vite";

const rootDir = fileURLToPath(new URL(".", import.meta.url));
const outDir = fileURLToPath(new URL("./dist", import.meta.url));

/**
 * Move `astryxStylex`'s layer-order statement out of `index.html` and into the
 * linked stylesheet, where `src/styles.css` already declares the same order.
 *
 * The daemon serves `default-src 'none'; style-src 'self'`, and the Tauri window
 * serves `style-src 'self'` too, so an inline `<style>` block is blocked in both.
 * `astryxStylex` writes that statement with a `writeBundle` hook, which is why
 * this hook runs at the same stage and after it. Any other inline style would be
 * silently refused by the CSP at runtime, so it fails the build here instead.
 */
function externalizeLayerStatement(): Plugin {
  return {
    name: "bleng-externalize-layer-statement",
    enforce: "post",
    writeBundle() {
      const file = resolve(outDir, "index.html");
      const html = readFileSync(file, "utf8");
      const stripped = html.replace(/<style>\s*@layer[^<]*<\/style>\s*/, "");
      if (/<style[\s>]/i.test(stripped) || /\sstyle\s*=/i.test(stripped)) {
        throw new Error(
          `${file} still carries an inline style; the served CSP (style-src 'self') would drop it`,
        );
      }
      writeFileSync(file, stripped);
    },
  };
}

// The build output is embedded into the Rust daemon (`apps/bleng-cli/build.rs`)
// and into the Tauri window (`frontendDist`), so it must have no inline scripts or
// inline styles. Astryx is built with `runtimeInjection: false` (StyleX's default in
// `astryxStylex`), so every rule lands in an emitted stylesheet instead of a runtime
// <style> tag.
export default defineConfig({
  plugins: [
    // Astryx source build: splits StyleX output into `astryx-base` (library) and
    // `product` layers, and resolves `@astryxdesign/core` to its TypeScript source.
    ...astryxStylex({
      rootDir,
      // Compile both RSD's web defaults and our css.create calls in the existing
      // product layer. A second StyleX pass would lose rules from the shared store.
      stylexOverrides: {
        importSources: ["@stylexjs/stylex", "stylex", { from: "react-strict-dom", as: "css" }],
      },
    }),
    react({
      // React Compiler. The dashboard is the product UI, so it is the place the compiler must
      // prove itself; the sample UIs use the same switch (`@vitejs/plugin-react` v6 drives it
      // through oxc, hence the `oxc-transform-react` dev dependency).
      compiler: true,
    }),
    externalizeLayerStatement(),
  ],
  // RSD's web entry calls stylex.create itself. Do not let Vite's dev optimizer
  // or Vitest's SSR externalization bypass the same static transform as build.
  optimizeDeps: {
    exclude: ["react-strict-dom"],
    // RSD imports the prebundled JSX runtime during the cold crawl. Waiting for
    // the crawl to finish before serving that dependency can block both sides.
    holdUntilCrawlEnd: false,
  },
  ssr: { noExternal: ["react-strict-dom"] },
  resolve: {
    dedupe: ["react", "react-dom", "react-strict-dom", "@stylexjs/stylex"],
    alias: {
      "@blengine/workbench-ui": fileURLToPath(new URL("../workbench-ui", import.meta.url)),
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      // The plugin's typed JS surface, consumed by source: this sample demonstrates the
      // adapter, so it must not depend on a published copy that would drift from `guest-js/`.
      "@blengine/tauri/commands": fileURLToPath(
        new URL("../../integrations/tauri-plugin-bleng/guest-js/commands.ts", import.meta.url),
      ),
      "@blengine/tauri": fileURLToPath(
        new URL("../../integrations/tauri-plugin-bleng/guest-js/index.ts", import.meta.url),
      ),
      // The generated client-protocol schema: the dashboard types against it directly, so a wire
      // change fails this build instead of drifting from a hand-written copy.
      "@blengine/bleng-core": fileURLToPath(
        new URL("../../crates/bleng-core/ts/index.ts", import.meta.url),
      ),
      "@blengine/bleng-wire": fileURLToPath(
        new URL("../../crates/bleng-wire/ts/index.ts", import.meta.url),
      ),
      "@blengine/scene-contract": fileURLToPath(
        new URL("../scene-contract/index.ts", import.meta.url),
      ),
      // `guest-js` lives outside this package, so Node resolution cannot walk to this project's
      // `node_modules`. The plugin's only peer dependency is the Tauri API.
      "@tauri-apps/api": fileURLToPath(
        new URL("./node_modules/@tauri-apps/api", import.meta.url),
      ),
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    modulePreload: { polyfill: false },
    sourcemap: false,
  },
  server: {
    // Fixed, because `tests/consumers/tauri-bleng/tauri.conf.json` names this port as its
    // `devUrl`: a silently shifted port would leave that app's Tauri dev server on a blank
    // window.
    port: 5173,
    strictPort: true,
    // `npm run dev` against a running daemon: the proxy must claim the daemon's own
    // origin, or the daemon's Origin check (correctly) refuses the WebSocket.
    proxy: {
      "/ws": {
        target: "http://127.0.0.1:7654",
        ws: true,
        changeOrigin: true,
        headers: { origin: "http://127.0.0.1:7654" },
      },
    },
  },
});
