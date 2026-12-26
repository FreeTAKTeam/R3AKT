import { renderToString } from "react-dom/server";
import FabricPage from "./fabric-page";
import Home from "./page";

// Built HTML file to the page prerendered into it.
export const pages: Record<string, () => string> = {
  "index.html": () => renderToString(<Home />),
  "fabric/index.html": () => renderToString(<FabricPage />),
};
