import { Overlay } from "./Overlay";
import { Settings } from "./Settings";

/** Both windows load this app; the window label decides which view to show. */
export function App({ windowLabel }: { windowLabel: string }) {
  return windowLabel === "overlay" ? <Overlay /> : <Settings />;
}
