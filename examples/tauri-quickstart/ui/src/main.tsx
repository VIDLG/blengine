import { Theme } from "@astryxdesign/core/theme";
import { neutralTheme } from "@astryxdesign/theme-neutral/built";
import { createRoot } from "react-dom/client";

import App from "@/App";
import "@astryxdesign/core/reset.css";
import "@astryxdesign/core/astryx.css";
import "@astryxdesign/theme-neutral/theme.css";
import "@astryxdesign/theme-neutral/fonts.css";

const root = document.getElementById("root");
if (!root) {
  throw new Error("#root is missing from index.html");
}

// One theme, so it is named here instead of through the `astryx theme` generator file the
// dashboard keeps (that file exists there because the product UI can switch themes).
//
// `mode="dark"` is deliberate: this sample is not the dashboard, and a reader who opens both on
// one phone should be able to tell them apart at a glance. The workbench follows the system's
// scheme; the quickstart is always dark.
createRoot(root).render(
  <Theme theme={neutralTheme} mode="dark">
    <App />
  </Theme>,
);
