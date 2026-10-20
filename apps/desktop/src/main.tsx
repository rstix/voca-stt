import { getCurrentWindow } from "@tauri-apps/api/window";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";

const windowLabel = getCurrentWindow().label;
// Lets the stylesheets tell the transparent indicator apart from the settings window.
document.documentElement.dataset.window = windowLabel;

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <App windowLabel={windowLabel} />
  </StrictMode>,
);
