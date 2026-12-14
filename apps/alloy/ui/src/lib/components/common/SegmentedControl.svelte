<script lang="ts">
  interface Option {
    value: string;
    label: string;
  }

  interface Props {
    options: Option[];
    value?: string;
    label?: string;
    disabled?: boolean;
    onchange?: (value: string) => void;
    class?: string;
  }

  let {
    options,
    value = $bindable(options[0]?.value || ''),
    label = 'Segmented options',
    disabled = false,
    onchange,
    class: className = ''
  }: Props = $props();

  let buttonElements: (HTMLButtonElement | null)[] = $state([]);

  function selectOption(optValue: string, focusIndex?: number) {
    if (disabled) return;
    value = optValue;
    onchange?.(optValue);
    if (focusIndex !== undefined && buttonElements[focusIndex]) {
      buttonElements[focusIndex]?.focus();
    }
  }

  function handleKeyDown(event: KeyboardEvent, index: number) {
    if (disabled) return;
    const len = options.length;
    if (len === 0) return;

    let nextIndex = index;

    if (event.key === 'ArrowRight' || event.key === 'ArrowDown') {
      event.preventDefault();
      nextIndex = (index + 1) % len;
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
      event.preventDefault();
      nextIndex = (index - 1 + len) % len;
    } else if (event.key === 'Home') {
      event.preventDefault();
      nextIndex = 0;
    } else if (event.key === 'End') {
      event.preventDefault();
      nextIndex = len - 1;
    }

    if (nextIndex !== index) {
      selectOption(options[nextIndex].value, nextIndex);
    }
  }
</script>

<div
  role="radiogroup"
  aria-label={label}
  aria-disabled={disabled || undefined}
  class="alloy-segmented-control {className}"
  class:disabled
>
  {#each options as opt, i}
    {@const isSelected = value === opt.value}
    <button
      type="button"
      role="radio"
      aria-checked={isSelected}
      aria-label={opt.label}
      tabindex={isSelected ? 0 : -1}
      disabled={disabled}
      bind:this={buttonElements[i]}
      onclick={() => selectOption(opt.value, i)}
      onkeydown={(e) => handleKeyDown(e, i)}
      class="alloy-segmented-option"
    >
      {opt.label}
    </button>
  {/each}
</div>

<style>
  .alloy-segmented-control {
    display: inline-flex;
    align-items: center;
    background-color: var(--alloy-color-surface-subtle);
    border: 1px solid var(--alloy-color-border-subtle);
    border-radius: var(--alloy-radii-md);
    padding: 3px;
    gap: 2px;
    user-select: none;
  }

  .alloy-segmented-control.disabled {
    opacity: 0.5;
  }

  .alloy-segmented-option {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: var(--alloy-spacing-scale-1) 10px; /* token-audit: control inset, sized by the segment not the layout grid */
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-regular);
    color: var(--alloy-color-text-secondary);
    background-color: transparent;
    border: none;
    border-radius: var(--alloy-radii-sm);
    cursor: pointer;
    box-shadow: none;
    transition: background-color var(--alloy-motion-duration-fast) ease, color var(--alloy-motion-duration-fast) ease;
    outline: none;
    white-space: nowrap;
  }

  .alloy-segmented-option[aria-checked='true'] {
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-primary);
    background-color: var(--alloy-color-surface-active);
    box-shadow: var(--alloy-elevation-sm);
  }

  .alloy-segmented-option:disabled {
    cursor: not-allowed;
  }

  .alloy-segmented-option:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
    z-index: 1;
  }

  /*
   * Phone and coarse pointers: segments are touch targets (44px high) and share the full width of
   * the control as equal flex items.
   */
  @media (max-width: 899px), (pointer: coarse) {
    .alloy-segmented-control {
      width: 100%;
      box-sizing: border-box;
    }
    .alloy-segmented-option {
      flex: 1 1 0;
      min-width: 0;
      min-height: var(--alloy-touch-target);
    }
  }
</style>
