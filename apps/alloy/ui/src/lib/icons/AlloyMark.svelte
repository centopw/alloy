<script lang="ts">
  /**
   * The Alloy symbol, taken verbatim from the approved brand kit
   * (`Alloy_Production_Brand_Kit/02_Logos_SVG/alloy-symbol-copper.svg`) and painted in
   * `currentColor` so it follows Ink, Paper or Copper with its container.
   *
   * Decorative by contract: every caller pairs it with a text or aria-label of its own, so the
   * glyph stays out of the accessibility tree. Height follows the 206:143 viewBox.
   */
  interface Props {
    /** Rendered width in px; the height keeps the viewBox ratio. */
    size?: number;
  }

  let { size = 24 }: Props = $props();
</script>

<svg
  class="alloy-mark"
  width={size}
  height={(size * 143) / 206}
  viewBox="0 0 206 143"
  fill="currentColor"
  aria-hidden="true"
  focusable="false"
>
  <path d="M11 143 C3 143 -2 137 1 129 L65 16 C71 5 80 0 92 0 L124 0 C142 0 150 10 142 25 L84 127 C79 137 72 143 62 143 Z" />
  <path d="M153 28 C155 28 157 31 159 35 L204 111 C211 123 205 130 193 130 L145 130 C134 130 126 126 121 117 L111 99 Z" />
</svg>

<style>
  .alloy-mark {
    display: block;
    flex: none;
  }
</style>
