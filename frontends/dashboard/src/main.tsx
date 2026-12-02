import { Theme } from "@astryxdesign/core/theme";
import { createRoot } from "react-dom/client";
import App from "./App";
import { defaultThemeSlug, themes } from "./astryx-themes";
import { PRODUCT_NAME } from "./brand";
import "./styles.css";

// Keep the browser tab in step with the heading; `index.html` carries the same name as the
// pre-hydration fallback.
document.title = PRODUCT_NAME;

const root = document.getElementById("root");
if (!root) {
  throw new Error("#root is missing from index.html");
}

createRoot(root).render(
  <Theme theme={themes[defaultThemeSlug]}>
    <App />
  </Theme>,
);
