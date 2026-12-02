// @amadeus-header
// summary: Verifies runtime endpoint validation.
// layer: test
// status: test-only
// feature_flags: none
// provides:
// - cmd: npm test
// uses:
// - module: apps/client/src/api.js
// invariants:
// - Invalid drafts fail with a stable translation key.
// side_effects: none
// tests:
// - cmd: npm test
// @end-amadeus-header

import assert from "node:assert/strict";
import test from "node:test";

import { validateApiBaseUrl } from "./api.js";

test("endpoint drafts accept web URLs and report a localizable validation error", () => {
  assert.equal(validateApiBaseUrl(" https://example.test/api/ "), "https://example.test/api");
  for (const value of ["", "invalid", "file:///tmp", "/api"]) {
    assert.throws(() => validateApiBaseUrl(value), { message: "Use an HTTP or HTTPS URL." });
  }
});
