import assert from "node:assert/strict";
import test from "node:test";
import cases from "../../shared/service-capability-cases.json" with { type: "json" };
import { projectExecutionView } from "../src/app/executionViewModel.ts";
import { projectServiceCapabilities } from "../src/app/runtimeAdapters/serviceCapabilityPolicy.ts";
import {
  galleryExecutionStatus,
  transitionGalleryExecutionStatus,
  transitionGalleryLegacyTrayAutostartDisable,
  transitionGalleryLegacyTrayExit,
  transitionGalleryRunProfile,
} from "../src/app/runtimeAdapters/browserGalleryExecution.ts";

const statusFor = (query) => galleryExecutionStatus(new URLSearchParams(query));

test("only a running service can disagree with the run profile", () => {
  const status = statusFor("system-service=ready");
  status.systemService.activeProfileDigest = "older";
  const running = projectExecutionView(status, null);
  assert.equal(running.profileIndicator.kind, "mismatch");
  assert.equal(running.serviceSummary.notice?.kind, "profile-mismatch");
  assert.equal(running.systemInjectionAction.state, "running-profile-mismatch");
  status.systemService.runtime = "stopped";
  const stopped = projectExecutionView(status, null);
  assert.equal(stopped.profileIndicator.kind, "service-off");
  assert.equal(stopped.serviceSummary.notice, null);
});

test("start requires a current stopped service, a clear tray and an idle operation", () => {
  const status = statusFor("system-service=ready&service-runtime=stopped");
  assert.equal(projectExecutionView(status, null).canStart, true);
  assert.equal(projectExecutionView(status, "save").canStart, false);
  const conflict = statusFor("system-service=ready&service-runtime=stopped&legacy-tray=trusted-current");
  assert.equal(projectExecutionView({ ...status, legacyTray: conflict.legacyTray }, null).canStart, false);
  status.systemService.runtime = "running";
  assert.equal(projectExecutionView(status, null).canStart, false);
  status.systemService.runtime = "stopped";
  status.systemService.installation = "outdated";
  assert.equal(projectExecutionView(status, null).canStart, false);
});

test("gallery injection activation excludes an outdated running ready matching-profile service", () => {
  const ready = statusFor("system-service=ready");
  assert.equal(ready.systemService.runtime, "running");
  assert.equal(ready.systemService.health, "ready");
  assert.equal(ready.systemService.activeProfileDigest, ready.expectedProfileDigest);
  const current = transitionGalleryRunProfile(ready, "ini\\Default.ini", false);
  assert.equal(current.systemInjectionActive, true);
  const outdated = transitionGalleryRunProfile({
    ...ready,
    systemService: { ...ready.systemService, installation: "outdated" },
  }, "ini\\Default.ini", false);
  assert.equal(outdated.systemModesSupported, true);
  assert.equal(outdated.systemService.runtime, "running");
  assert.equal(outdated.systemService.health, "ready");
  assert.equal(outdated.systemService.activeProfileDigest, outdated.expectedProfileDigest);
  assert.equal(outdated.systemInjectionActive, false);
});

for (const { name, input, expected } of cases) {
  test(`shared service capability projection matches ${name}`, () => {
    assert.deepEqual(projectServiceCapabilities(input), expected);
  });
}

test("gallery capability projection preserves drift, tray clamps and absent transitions", () => {
  const status = statusFor("system-service=ready&legacy-tray=trusted-current&legacy-startup=hkcu-run&legacy=migration-available");
  assert.equal(status.systemModesSupported, true);
  assert.equal(status.legacyMacTray?.migrationAvailable, true);
  assert.equal(status.systemService.canStop, true);
  assert.equal(status.systemService.canRemove, false);
  const process = status.legacyTray.process;
  assert.equal(process.state, "trusted-current-session");
  const exited = transitionGalleryLegacyTrayExit(status, process);
  assert.equal(exited.systemModesSupported, true);
  assert.equal(exited.systemInjectionActive, false);
  assert.equal(exited.systemService.canRemove, false);
  assert.equal(exited.legacyMacTray?.migrationAvailable, true);
  const cleared = transitionGalleryLegacyTrayAutostartDisable(exited);
  assert.equal(cleared.systemService.canRemove, true);
  const stopped = transitionGalleryExecutionStatus(cleared, "stop");
  const drifted = transitionGalleryRunProfile({
    ...stopped,
    systemService: { ...stopped.systemService, configurationDrift: true },
  }, "ini\\Default.ini", false);
  assert.equal(drifted.systemService.configurationDrift, true);
  assert.equal(drifted.systemService.canStart, false);
  assert.equal(drifted.systemService.canRepair, true);
  const removed = transitionGalleryExecutionStatus(stopped, "remove");
  assert.equal(removed.systemService.backend, "none");
  assert.equal(removed.systemService.canInstall, true);
  assert.equal(removed.systemService.canRemove, false);
  const absent = statusFor("system-service=migration-available");
  assert.equal(absent.systemService.backend, "none");
  assert.equal(absent.systemService.canInstall, true);
  assert.equal(absent.systemService.canRemove, false);
  const deleting = statusFor("system-service=delete-pending");
  assert.equal(deleting.systemService.runtime, "unknown");
  assert.equal(deleting.systemService.canRemove, false);
});

test("running legacy migration requires a trusted binary regardless of a declared capability", () => {
  const fixture = cases.find((candidate) => candidate.name === "legacy-migration-available");
  const input = {
    ...fixture.input,
    legacy: { presence: "owned", state: "running", migrationAvailable: true },
  };
  assert.equal(projectServiceCapabilities(input).migrationAvailable, false);
  assert.equal(projectServiceCapabilities({
    ...input,
    legacy: { ...input.legacy, trustedBinaryAvailable: true },
  }).migrationAvailable, true);
});

test("gallery publication state follows designation and preserves pending changes across start and stop", () => {
  const pending = statusFor("run-profile-pending=1");
  assert.equal(pending.runProfilePublication, "pending");
  const stopped = transitionGalleryExecutionStatus(pending, "stop");
  assert.equal(stopped.runProfilePublication, "pending");
  assert.equal(transitionGalleryExecutionStatus(stopped, "start").runProfilePublication, "pending");
  assert.equal(transitionGalleryRunProfile(stopped, "Profiles\\Gallery.ini", false).runProfilePublication, "published");
  const unapplied = statusFor("profile-unapplied=1&run-profile-pending=1");
  assert.equal(unapplied.runProfilePublication, "unknown");
  assert.equal(transitionGalleryExecutionStatus(unapplied, "start").runProfilePublication, "published");
});
