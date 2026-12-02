// @amadeus-header
// summary: Shares the active web client translator across workspace components.
// layer: ui
// status: active
// feature_flags: none
// provides:
// - const: TranslationContext
// uses:
// - fn: translate
// invariants:
// - Components outside the workspace provider fall back to English.
// side_effects: none
// tests:
// - cmd: npm run build
// @end-amadeus-header

import { createContext } from "react";
import { translate } from "./i18n";

export const TranslationContext = createContext((key, variables) => translate("en", key, variables));
