// Sizes of the page bitmaps in screen pixels (issue #90). Pure functions,
// tested in tests/render-geom.test.mjs.

/** Zoom, in CSS pixels per point, at which a page of `areaPt` square
 * points is rendered as a whole: the view zoom, capped by the bitmap
 * budget `maxPixels` (screen pixels) and by `detailScale`, the sharpness
 * of a proxied scan in screen pixels per point (0 or null: none). `scale`:
 * screen pixels per CSS pixel. */
export function baseZoom(zoom: number, areaPt: number, scale: number, maxPixels: number, detailScale: number | null): number {
  let z = Math.min(zoom, Math.sqrt(maxPixels / Math.max(1, areaPt)) / scale);
  if (detailScale) z = Math.min(z, detailScale / scale);
  return z;
}

/** The CSS-pixel window (`x0`,`y0`)–(`x1`,`y1`) of a page in screen
 * pixels: where it starts and how large it is. Both ends are rounded on
 * their own, so that windows side by side neither overlap nor leave a gap. */
export function screenRect(x0: number, y0: number, x1: number, y1: number, scale: number): { x: number; y: number; width: number; height: number } {
  const x = Math.round(x0 * scale), y = Math.round(y0 * scale);
  return { x, y, width: Math.round(x1 * scale) - x, height: Math.round(y1 * scale) - y };
}

/** CSS size at which a bitmap of `pixels` screen pixels is shown pixel for
 * pixel. */
export function cssSize(pixels: number, scale: number): number {
  return pixels / scale;
}

// ---------- Zoom in per cent (issue #94) ----------

/** CSS pixels per point at 100 %: 96 dpi, as in Acrobat and the browsers. */
export const PX_PER_PT = 96 / 72;
/** Smallest and largest zoom in per cent. */
export const MIN_PERCENT = 10;
export const MAX_PERCENT = 800;
/** "Automatic" never enlarges a page beyond this. */
export const AUTO_MAX_PERCENT = 125;

/** Zoom (CSS pixels per point) of a percentage. */
export function zoomOfPercent(percent: number): number {
  return (percent / 100) * PX_PER_PT;
}

/** Percentage of a zoom (CSS pixels per point). */
export function percentOfZoom(zoom: number): number {
  return (zoom / PX_PER_PT) * 100;
}

/** A zoom within the limits. */
export function clampZoom(zoom: number): number {
  return Math.max(zoomOfPercent(MIN_PERCENT), Math.min(zoomOfPercent(MAX_PERCENT), zoom));
}

/** "Automatic": the page as wide as the window (`fitWidth`: that zoom),
 * but not enlarged beyond [`AUTO_MAX_PERCENT`]. */
export function autoZoom(fitWidth: number): number {
  return clampZoom(Math.min(fitWidth, zoomOfPercent(AUTO_MAX_PERCENT)));
}

/** The next stop above (`dir` 1) or below (-1) `zoom` among `percents`
 * (ascending); the last one in that direction if there is none. */
export function nextZoomStop(zoom: number, dir: 1 | -1, percents: readonly number[]): number {
  const stops = percents.map(zoomOfPercent);
  if (dir > 0) return stops.find((v) => v > zoom + 0.001) ?? stops[stops.length - 1];
  return [...stops].reverse().find((v) => v < zoom - 0.001) ?? stops[0];
}
