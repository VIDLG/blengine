import { Theme } from "@astryxdesign/core/theme";
import { createRoot } from "react-dom/client";
import App from "./App";
import { defaultThemeSlug, themes } from "./astryx-themes";
import "./styles.css";

const root = document.getElementById("root");
if (!root) {
  throw new Error("#root is missing from index.html");
}

createRoot(root).render(
  <Theme theme={themes[defaultThemeSlug]}>
    <App />
  </Theme>,
);
