<script setup lang="ts">
// Native dialog semantics are provided by BaseDialog with deterministic initial focus and restoration.
import { computed, ref, useId, useSlots } from 'vue';
import { useI18n } from 'vue-i18n';

import AppButton from './AppButton.vue';
import BaseDialog from './BaseDialog.vue';
import UiIcon from './UiIcon.vue';

const { t } = useI18n();

type CancelReason = 'cancel-button' | 'escape' | 'backdrop';

const props = withDefaults(
  defineProps<{
    open: boolean;
    title: string;
    description?: string;
    confirmLabel?: string;
    cancelLabel?: string;
    tone?: 'default' | 'danger';
    busy?: boolean;
    busyLabel?: string;
    closeOnBackdrop?: boolean;
    closeOnConfirm?: boolean;
    initialFocus?: 'cancel' | 'confirm' | 'dialog';
  }>(),
  {
    tone: 'default',
    busy: false,
    closeOnBackdrop: true,
    closeOnConfirm: true,
    initialFocus: 'cancel',
  },
);

const emit = defineEmits<{
  'update:open': [value: boolean];
  confirm: [];
  cancel: [reason: CancelReason];
}>();

const slots = useSlots();
const uid = useId();
const titleId = 'vs-dialog-title-' + uid;
const descriptionId = 'vs-dialog-description-' + uid;
const baseDialog = ref<InstanceType<typeof BaseDialog> | null>(null);
const cancelButton = ref<InstanceType<typeof AppButton> | null>(null);
const confirmButton = ref<InstanceType<typeof AppButton> | null>(null);
const hasDescription = computed(() => Boolean(props.description || slots.description));

function componentElement(component: InstanceType<typeof AppButton> | null): HTMLElement | null {
  const element = component?.$el;
  return element instanceof HTMLElement ? element : null;
}

function resolveInitialFocus(): HTMLElement | null {
  if (props.initialFocus === 'confirm') return componentElement(confirmButton.value);
  if (props.initialFocus === 'dialog') return baseDialog.value?.panel ?? null;
  return componentElement(cancelButton.value);
}

function requestCancel(reason: CancelReason) {
  if (props.busy) return;
  emit('cancel', reason);
  emit('update:open', false);
}

function onConfirm() {
  if (props.busy) return;
  emit('confirm');
  if (props.closeOnConfirm) emit('update:open', false);
}
</script>

<template>
  <BaseDialog
    ref="baseDialog"
    :open="open"
    :ariaLabelledby="titleId"
    :ariaDescribedby="hasDescription ? descriptionId : undefined"
    :busy="busy"
    :close-on-backdrop="closeOnBackdrop"
    :initial-focus="resolveInitialFocus"
    @cancel="emit('cancel', $event)"
    @update:open="emit('update:open', $event)"
  >
    <div class="vs-dialog__heading">
      <div v-if="tone === 'danger'" class="vs-dialog__tone-icon" aria-hidden="true">
        <UiIcon name="alert-triangle" :size="20" />
      </div>
      <div>
        <h2 :id="titleId" class="vs-dialog__title">{{ title }}</h2>
        <div v-if="hasDescription" :id="descriptionId" class="vs-dialog__description">
          <slot name="description">{{ description }}</slot>
        </div>
      </div>
    </div>
    <div v-if="$slots.default" class="vs-dialog__body"><slot /></div>
    <div class="vs-dialog__actions">
      <AppButton
        ref="cancelButton"
        variant="secondary"
        :label="cancelLabel || t('_common.cancel')"
        :disabled="busy"
        @click="requestCancel('cancel-button')"
      />
      <AppButton
        ref="confirmButton"
        :variant="tone === 'danger' ? 'danger' : 'primary'"
        :label="confirmLabel || t('ui.common.confirm')"
        :busy="busy"
        :busy-label="busyLabel || t('ui.common.working')"
        @click="onConfirm"
      />
    </div>
  </BaseDialog>
</template>
