import { startI18n } from "./i18n/start";
import "./styles.css";

// Labels in module-level tables are translated as their module loads, so the language has to be
// active before any of the app's modules is.
void startI18n().then(() => import("./root"));
