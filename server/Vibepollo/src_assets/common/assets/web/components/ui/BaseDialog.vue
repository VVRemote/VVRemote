<script setup lang="ts">
import { computed, ref, useId, type StyleValue } from 'vue';

import { useDialogFocus, type DialogCloseReason } from '@/composables/useDialogFocus';

type ClassBinding = string | Record<string, boolean> | Array<string | Record<string, boolean>>;

type BaseDialogLabelProps =
  | { title: string; ariaLabelledby?: string; ariaLabel?: string }
  | { title?: string; ariaLabelledby: string; ariaLabel?: string }
  | { title?: string; ariaLabelledby?: string; ariaLabel: string };

type BaseDialogProps = BaseDialogLabelProps & {
  open: boolean;
  ariaDescribedby?: string;
  busy?: boolean;
  closeOnBackdrop?: boolean;
  dialogClass?: ClassBinding;
  panelClass?: ClassBinding;
  dialogStyle?: StyleValue;
  initialFocus?: () => HTMLElement | null;
  restoreFocus?: () => HTMLElement | null;
};

const {
  open,
  title,
  ariaLabelledby,
  ariaLabel,
  ariaDescribedby,
  busy = false,
  closeOnBackdrop = true,
  dialogClass = 'vs-dialog',
  panelClass = 'vs-dialog__panel',
  dialogStyle,
  initialFocus,
  restoreFocus,
} = defineProps<BaseDialogProps>();

const emit = defineEmits<{
  'update:open': [value: boolean];
  cancel: [reason: DialogCloseReason];
}>();

const uid = useId();
const generatedTitleId = `vs-dialog-title-${uid}`;
const dialog = ref<HTMLDialogElement | null>(null);
const panel = ref<HTMLElement | null>(null);

const resolvedAriaLabelledby = computed(
  () => ariaLabelledby || (title ? generatedTitleId : undefined),
);
const resolvedAriaLabel = computed(() => (resolvedAriaLabelledby.value ? undefined : ariaLabel));

const { onNativeCancel, onDialogClick, onKeydown } = useDialogFocus({
  dialogRef: dialog,
  panelRef: panel,
  open: () => open,
  busy: () => busy,
  closeOnBackdrop: () => closeOnBackdrop,
  resolveInitialFocus: () => initialFocus?.() ?? panel.value,
  resolveRestoreFocus: () => restoreFocus?.() ?? null,
  onRequestClose: (reason) => {
    emit('cancel', reason);
    emit('update:open', false);
  },
});

defineExpose({
  dialog,
  panel,
  titleId: generatedTitleId,
});
</script>

<template>
  <Teleport to="body">
    <dialog
      ref="dialog"
      :class="dialogClass"
      :style="dialogStyle"
      :aria-labelledby="resolvedAriaLabelledby"
      :aria-label="resolvedAriaLabel"
      :aria-describedby="ariaDescribedby"
      :aria-busy="busy ? 'true' : undefined"
      @cancel="onNativeCancel"
      @click="onDialogClick"
      @keydown="onKeydown"
    >
      <section ref="panel" :class="panelClass" tabindex="-1">
        <h2 v-if="title && !ariaLabelledby" :id="generatedTitleId" class="vs-dialog__title">
          {{ title }}
        </h2>
        <slot :title-id="generatedTitleId" :panel="panel" />
      </section>
    </dialog>
  </Teleport>
</template>
