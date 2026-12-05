// Rustloader Companion — target tests.
// SPDX-License-Identifier: MIT (same license as rustloader itself).
//
// Run:  node --test extension/chrome/target.test.js

import test from "node:test";
import assert from "node:assert/strict";
import { target } from "./target.js";

const magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";

test("a magnet link is sent as it is, and marked", () => {
  assert.deepEqual(target({ linkUrl: magnet, pageUrl: "https://a/list" }), {
    url: magnet,
    magnet: true,
  });
  assert.equal(target({ linkUrl: "MAGNET:?xt=urn:btih:abc" }).magnet, true);
});

test("a media element comes before its link, a link before the page", () => {
  const info = { srcUrl: "https://a/v.mp4", linkUrl: magnet, pageUrl: "https://a/" };
  assert.deepEqual(target(info), { url: "https://a/v.mp4", magnet: false });
  assert.equal(target({ pageUrl: "https://a/" }, { url: "https://b/" }).url, "https://a/");
  assert.equal(target({}, { url: "https://b/" }).url, "https://b/");
});

test("anything else is not sent", () => {
  assert.equal(target({ linkUrl: "javascript:alert(1)" }), null);
  assert.equal(target({ linkUrl: "file:///etc/hosts" }), null);
  assert.equal(target({ linkUrl: "magnet-ish:?x" }), null);
  assert.equal(target({}, undefined), null);
});
