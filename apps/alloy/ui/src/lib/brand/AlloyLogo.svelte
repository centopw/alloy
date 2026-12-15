<script lang="ts">
  /**
   * Full horizontal Alloy logo (mark + outlined wordmark, no font dependency).
   *
   * Per `Alloy_Production_Brand_Kit/06_Design_System` (`tokens.json`, `contrast.json`):
   * - Dark / AMOLED backgrounds use `alloy-horizontal-white-outlined.svg` (17.61:1 on Ink).
   * - Light backgrounds use `alloy-horizontal-ink-outlined.svg` (16.13:1 on Paper).
   * Switching via `:root[data-theme-mode='light']` matches `app.css` and prevents a flash before
   * Svelte hydration.
   */
  import logoWhite from './alloy-horizontal-white-outlined.svg';
  import logoInk from './alloy-horizontal-ink-outlined.svg';
  import { t } from '$lib/i18n';
</script>

<span class="alloy-logo-wrap">
  <img src={logoWhite} alt={t('brand-name')} class="alloy-logo logo-dark" draggable="false" />
  <img src={logoInk} alt={t('brand-name')} class="alloy-logo logo-light" draggable="false" />
</span>

<style>
  .alloy-logo-wrap {
    display: inline-flex;
    align-items: center;
    max-width: 100%;
    line-height: 0;
    user-select: none;
  }

  .alloy-logo {
    display: block;
    height: var(--alloy-logo-height, 24px);
    width: auto;
    max-width: 100%;
    object-fit: contain;
    object-position: left center;
  }

  .logo-light {
    display: none;
  }

  :global(:root[data-theme-mode='light']) .logo-dark {
    display: none;
  }

  :global(:root[data-theme-mode='light']) .logo-light {
    display: block;
  }
</style>
