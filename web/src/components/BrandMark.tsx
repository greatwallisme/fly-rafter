/** Fly Rafter brand mark (repo `assets/fr.svg`).
 *
 * Rendered as a currentColor mask so the same asset follows the active
 * light/dark ink without duplicating or recoloring the SVG. The surrounding
 * slot owns layout/color (`brandMark`, `railMark`, `heroMark`). The asset's
 * artwork bounds are 768x561 inside its padded 954x954 viewBox, so `size` is
 * the rendered glyph height and the width follows that artwork aspect ratio.
 */

import type { JSX } from 'react'

/** Artwork width / height inside `assets/fr.svg`'s 954x954 viewBox. */
const BRAND_LOGO_ASPECT = 768 / 561

/** Props for {@link BrandMark}. */
export interface BrandMarkProps {
  /** Rendered glyph height in CSS pixels (default 24); width keeps the
   * repository asset's artwork aspect ratio. */
  readonly size?: number
}

/** Render the Fly Rafter brand mark from the repository SVG asset. */
export function BrandMark({ size = 24 }: BrandMarkProps): JSX.Element {
  return (
    <span
      className="brandLogo"
      data-brand-logo="fr-svg"
      aria-hidden="true"
      style={{ width: Math.round(size * BRAND_LOGO_ASPECT * 100) / 100, height: size }}
    />
  )
}
