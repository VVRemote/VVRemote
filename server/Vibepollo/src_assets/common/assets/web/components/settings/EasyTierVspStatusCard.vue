<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { apiGet, apiPost } from '@/api/client';
import { StatusBadge, UiIcon } from '@/components/ui';

/**
 * 1:1 TypeScript mirror of `confighttp::getEasyTierVspStatus` (`src/confighttp_easytier.cpp`).
 */
interface EasyTierVspStatusPayload {
  status?: boolean;
  easytier?: {
    ffi_compiled_in?: boolean;
    enabled?: boolean;
    running?: boolean;
    instance_name?: string;
    data_plane?: string;
    virtual_nic?: boolean;
    double_encryption?: boolean;
    mtu_strategy?: string;
    need_p2p?: boolean;
    strict_p2p_only?: boolean;
    enable_upnp?: boolean;
    sym_hole_punching?: boolean;
    listener_port?: number;
    min_peer_route_cost?: number;
    active_config_digest?: string;
    network_info?: Record<string, unknown>;
    last_error?: string;
  };
  vsp?: {
    quic_enabled?: boolean;
    quic_running?: boolean;
    quic_bound_port?: number;
    quic_udp_port?: number;
    gateway_port_mapper_active?: boolean;
    mapped_wan_endpoint?: string;
    client_connected?: boolean;
    zero_tax_dynamic_fec?: boolean;
    ltr_frame_repair?: boolean;
    dynamic_hdr_sideband?: boolean;
    npu_mv_assist?: boolean;
    duplex_mic_aec?: boolean;
    spatial_audio_objects?: boolean;
    allow_winlogon_secure_desktop?: boolean;
    winlogon_secure_desktop_authorized?: boolean;
    privacy_curtain_enabled?: boolean;
    privacy_curtain_active?: boolean;
    privacy_curtain_hotkey_latched_off?: boolean;
    vdd_disconnect_grace_sec?: number;
    vdd_phase?: number;
    uplink_mic_frames_decoded?: number;
    wire_e2e_timestamps_active?: boolean;
  };
}

const props = defineProps<{
  configuredQuicPort: number;
  easytierEnabledDraft: boolean;
  vspEnabledDraft?: boolean;
  needP2pDraft: boolean;
  upnpDraft: boolean;
  wireObsDraft: boolean;
  privacyCurtainDraft?: boolean;
  refreshRevision?: number;
}>();

const emit = defineEmits<{
  (e: 'privacyCurtainOff'): void;
}>();

const { t } = useI18n();
const statusData = ref<EasyTierVspStatusPayload | null>(null);
const probing = ref(false);
const turningOffCurtain = ref(false);

const effectiveVspPort = computed(() => {
  const bound = statusData.value?.vsp?.quic_bound_port ?? 0;
  if (bound > 0) return bound;
  return statusData.value?.vsp?.quic_udp_port ?? props.configuredQuicPort;
});

const mappedWanEndpoint = computed(() => (statusData.value?.vsp?.mapped_wan_endpoint ?? '').trim());

const showGatewayMapperBadge = computed(
  () =>
    mappedWanEndpoint.value.length > 0 ||
    Boolean(statusData.value?.vsp?.gateway_port_mapper_active || props.upnpDraft),
);

const showCurtainQuickOff = computed(
  () =>
    Boolean(
      statusData.value?.vsp?.privacy_curtain_active ||
      statusData.value?.vsp?.privacy_curtain_enabled ||
      props.privacyCurtainDraft,
    ),
);

async function fetchStatus(): Promise<void> {
  try {
    statusData.value = await apiGet<EasyTierVspStatusPayload>('/api/vsp/easytier/status');
  } catch {
    // Endpoint optional when running against mock preview servers.
  }
}

async function reprobeRoutes(): Promise<void> {
  if (probing.value) return;
  probing.value = true;
  try {
    await apiPost('/api/vsp/easytier/refresh');
    await fetchStatus();
  } catch {
    // Non-fatal
  } finally {
    probing.value = false;
  }
}

async function quickTurnOffPrivacyCurtain(): Promise<void> {
  if (turningOffCurtain.value) return;
  turningOffCurtain.value = true;
  try {
    await apiPost('/api/vsp/easytier/privacy-curtain', { enabled: false });
    emit('privacyCurtainOff');
    await fetchStatus();
  } catch {
    emit('privacyCurtainOff');
  } finally {
    turningOffCurtain.value = false;
  }
}

watch(
  () => props.refreshRevision,
  () => {
    void fetchStatus();
  },
);

onMounted(() => {
  void fetchStatus();
});
</script>

<template>
  <section class="et-vsp-card" :aria-label="t('ui.settings.easytier_card.title')">
    <div class="et-vsp-card__header">
      <div>
        <h3>{{ t('ui.settings.easytier_card.title') }}</h3>
        <p>{{ t('ui.settings.easytier_card.description') }}</p>
      </div>
      <div class="et-vsp-card__actions">
        <button
          v-if="showCurtainQuickOff"
          class="button button--secondary button--compact"
          type="button"
          :disabled="turningOffCurtain"
          @click="quickTurnOffPrivacyCurtain"
        >
          {{
            t(
              turningOffCurtain
                ? 'ui.settings.easytier_card.turning_off_curtain'
                : 'ui.settings.easytier_card.turn_off_curtain',
            )
          }}
        </button>
        <button
          v-if="statusData?.easytier?.running || props.easytierEnabledDraft"
          class="button button--secondary button--compact"
          type="button"
          :disabled="probing"
          @click="reprobeRoutes"
        >
          <UiIcon name="refresh" />
          {{
            t(
              probing
                ? 'ui.settings.easytier_card.refreshing'
                : 'ui.settings.easytier_card.refresh_routes',
            )
          }}
        </button>
      </div>
    </div>

    <div class="et-vsp-card__badges">
      <StatusBadge
        :tone="
          statusData?.easytier?.running
            ? 'success'
            : props.easytierEnabledDraft
              ? 'warning'
              : 'neutral'
        "
      >
        {{
          t(
            statusData?.easytier?.running
              ? 'ui.settings.easytier_card.p2p_running'
              : props.easytierEnabledDraft
                ? 'ui.settings.easytier_card.p2p_standby'
                : 'ui.settings.easytier_card.p2p_disabled',
          )
        }}
      </StatusBadge>

      <StatusBadge
        :tone="statusData?.easytier?.running || props.easytierEnabledDraft ? 'info' : 'neutral'"
      >
        {{ t('ui.settings.easytier_card.raw_pipe_badge') }}
      </StatusBadge>

      <StatusBadge v-if="props.needP2pDraft" tone="success">
        {{ t('ui.settings.easytier_card.need_p2p_badge') }}
      </StatusBadge>

      <StatusBadge v-if="props.upnpDraft" tone="info">
        {{ t('ui.settings.easytier_card.upnp_badge') }}
      </StatusBadge>

      <StatusBadge
        v-if="props.vspEnabledDraft !== false"
        :tone="statusData?.vsp?.quic_running ? 'success' : 'info'"
      >
        {{
          t('ui.settings.easytier_card.vsp_badge', {
            port: effectiveVspPort,
          })
        }}
      </StatusBadge>

      <StatusBadge
        v-if="showGatewayMapperBadge"
        :tone="mappedWanEndpoint ? 'success' : 'neutral'"
      >
        {{
          mappedWanEndpoint
            ? t('ui.settings.easytier_card.wan_mapped_badge', { endpoint: mappedWanEndpoint })
            : t('ui.settings.easytier_card.wan_unmapped_badge')
        }}
      </StatusBadge>

      <StatusBadge
        :tone="
          statusData?.vsp?.privacy_curtain_active
            ? 'warning'
            : (statusData?.vsp?.privacy_curtain_enabled ?? props.privacyCurtainDraft)
              ? 'info'
              : 'neutral'
        "
      >
        {{
          t(
            statusData?.vsp?.privacy_curtain_active
              ? 'ui.settings.easytier_card.curtain_active'
              : statusData?.vsp?.privacy_curtain_hotkey_latched_off
                ? 'ui.settings.easytier_card.curtain_hotkey_off'
                : 'ui.settings.easytier_card.curtain_off',
          )
        }}
      </StatusBadge>

      <StatusBadge
        :tone="
          (statusData?.vsp?.wire_e2e_timestamps_active ?? props.wireObsDraft) ? 'warning' : 'neutral'
        "
      >
        {{
          t(
            (statusData?.vsp?.wire_e2e_timestamps_active ?? props.wireObsDraft)
              ? 'ui.settings.easytier_card.obs_on'
              : 'ui.settings.easytier_card.obs_off',
          )
        }}
      </StatusBadge>
    </div>
    <p v-if="statusData?.easytier?.last_error" class="et-vsp-card__error" role="status">
      {{ statusData.easytier.last_error }}
    </p>
  </section>
</template>

<style scoped>
.et-vsp-card {
  margin-bottom: var(--vs-space-24);
  padding: var(--vs-space-20);
  border: 1px solid var(--vs-color-border-subtle);
  border-radius: var(--vs-radius-card);
  background: var(--vs-color-bg-surface);
}

.et-vsp-card__header {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  justify-content: space-between;
  gap: var(--vs-space-12);
}

.et-vsp-card__actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--vs-space-8);
}

.et-vsp-card__header h3 {
  margin: 0;
  font-size: 16px;
  line-height: 24px;
}

.et-vsp-card__header p {
  margin: var(--vs-space-4) 0 0;
  color: var(--vs-color-text-secondary);
  font-size: 13px;
}

.et-vsp-card__badges {
  display: flex;
  flex-wrap: wrap;
  gap: var(--vs-space-8);
  margin-top: var(--vs-space-16);
}

.et-vsp-card__error {
  margin: var(--vs-space-12) 0 0;
  color: var(--vs-color-status-warning);
  font-size: 13px;
}
</style>
