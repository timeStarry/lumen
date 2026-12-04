/**
 * Compact 14×14 frame-with-corner-triangles glyph for Highlight/Shadow Clipping Warning.
 * Mirrors the histogram corner clipping triangles in EditPanel; neutral monochrome when off,
 * subtle blue/red corner accents when active (`aria-pressed="true"`).
 */
export default function ClippingIcon() {
  return (
    <svg
      class="zoom-clip-icon"
      width="14"
      height="14"
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
    >
      <rect
        x="1.75"
        y="2.75"
        width="12.5"
        height="10.5"
        rx="1.75"
        stroke="currentColor"
        stroke-width="1.3"
      />
      <polygon class="clip-tri-shadow" points="3.75,4.75 7.25,4.75 3.75,8.25" />
      <polygon class="clip-tri-highlight" points="12.25,4.75 8.75,4.75 12.25,8.25" />
    </svg>
  );
}
