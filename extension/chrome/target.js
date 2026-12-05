// Rustloader Companion — what a right-click sends.
// SPDX-License-Identifier: MIT (same license as rustloader itself).

/**
 * The address a context-menu click is about: a media element's source, a
 * link's target, or the page. `null` when it is none Rustloader takes.
 *
 * A magnet link names a torrent, not a page: it is sent as it is, and the
 * caller sends no cookies and no page address with it.
 */
export function target(info, tab) {
  const url = info.srcUrl || info.linkUrl || info.pageUrl || tab?.url;
  if (!url) return null;
  if (/^magnet:\?/i.test(url)) return { url, magnet: true };
  if (/^https?:\/\//i.test(url)) return { url, magnet: false };
  return null;
}
