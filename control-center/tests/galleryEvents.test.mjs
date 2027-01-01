import assert from "node:assert/strict";
import { after, test } from "node:test";

globalThis.window = { location: { search: "?events-archive" } };
after(() => { delete globalThis.window; });
const { browserGalleryAdapter: gallery } = await import("../src/app/runtimeAdapters/browserGalleryAdapter.ts");

test("recent activity keeps only eligible info and notice events, oldest first", async () => {
  const recent = await gallery.loadRecentActivity();
  assert.deepEqual(recent.map((event) => event.code), [
    "service-installed", "service-started", "service-health-changed", "service-health-changed",
    "preview-helper-connected", "profile-verified", "service-started", "profile-applied",
  ]);
});

test("summary includes the seven-day boundary but excludes older warnings and errors", async () => {
  const { total, warnings, errors } = await gallery.loadEventLogSummary();
  assert.deepEqual({ total, warnings, errors }, { total: 21, warnings: 4, errors: 3 });
});
