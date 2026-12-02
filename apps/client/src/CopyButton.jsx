// @amadeus-header
// summary: Copies text and reports clipboard success or failure in the current language.
// layer: ui
// status: active
// feature_flags: none
// provides:
// - fn: CopyButton
// uses:
// - const: TranslationContext
// invariants:
// - A failed clipboard request never reports a successful copy.
// side_effects:
// - Writes user-selected text to the clipboard.
// tests:
// - cmd: npm run build
// @end-amadeus-header

import { useContext, useEffect, useRef, useState } from "react";
import { Check, Copy, WarningCircle } from "@phosphor-icons/react";
import { TranslationContext } from "./translationContext";

export function CopyButton({ text, label }) {
  const t = useContext(TranslationContext);
  const [status, setStatus] = useState("idle");
  const timer = useRef(null);
  useEffect(() => () => clearTimeout(timer.current), []);

  const copy = async () => {
    clearTimeout(timer.current);
    try {
      await navigator.clipboard.writeText(text);
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
    timer.current = setTimeout(() => setStatus("idle"), 2400);
  };

  const Icon = status === "copied" ? Check : status === "failed" ? WarningCircle : Copy;
  const name = t(status === "copied" ? "Copied" : status === "failed" ? "Copy failed" : label);
  return (
    <>
      {status === "failed" && <small role="status">{name}</small>}
      <button type="button" onClick={copy} aria-label={name} title={name}><Icon aria-hidden="true" /></button>
    </>
  );
}
