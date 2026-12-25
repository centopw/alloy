<script lang="ts">
  import ConfirmDialog from '../common/ConfirmDialog.svelte';
  import TagEditDialog from './TagEditDialog.svelte';
  import { tags } from '$lib/stores/tags.svelte';
  import { deleteTag, tagDeleteMessage, type TagDeleteTarget } from '../shell/tagMenu';
  import { t } from '$lib/i18n';

  /**
   * The rename and delete dialogs for a tag with their state, shared by the rail and the room list so
   * neither carries its own copy. A host renders `<TagDialogs bind:this={dialogs} />` and opens one
   * from its tag menu: `dialogs.rename(id)` or `dialogs.remove(target)`.
   */
  let renameTagId = $state<string | null>(null);
  let pendingDelete = $state<TagDeleteTarget | null>(null);

  export function rename(id: string): void {
    renameTagId = id;
  }

  export function remove(target: TagDeleteTarget): void {
    pendingDelete = target;
  }

  const renameTag = $derived(tags.defs.find((d) => d.id === renameTagId) ?? null);

  /** Close first: the confirmation must not sit over the dialog while the removal is in flight. */
  async function confirmDelete() {
    if (!pendingDelete) return;
    const id = pendingDelete.id;
    pendingDelete = null;
    await deleteTag(id);
  }
</script>

{#if renameTag}
  <TagEditDialog open tag={renameTag} onclose={() => (renameTagId = null)} />
{/if}

<ConfirmDialog
  open={pendingDelete !== null}
  title={t('sidebar-delete-tag')}
  message={tagDeleteMessage(pendingDelete)}
  confirmLabel={t('sidebar-delete-tag')}
  danger
  onconfirm={confirmDelete}
  onclose={() => (pendingDelete = null)}
/>
