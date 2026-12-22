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
