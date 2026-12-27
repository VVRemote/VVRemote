import { version as appVersion } from '../../../package.json';
import { changeLanguage, normalizeLanguage, renderUiText, tr, useI18n, type UiText } from '@/i18n';
import { useRef, useState } from 'react';
import { ExitButton } from '@/components/layout/ExitConfirmation';
import { ControllerSettingsCard } from '@/features/controller/ControllerSettingsCard';
import { Badge, Button, Card, Input, SelectField, Switch } from '@/components/ui/Primitives';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import {
  formatInstallProgressLabel,
  releaseLabel,
  useAppUpdaterStore,
} from '@/features/update/useAppUpdater';
import { hasTauriInternals } from '@/lib/tauriBridge';
import {
  useWorkbenchStore,
  type UiScalePreset,
} from '@/store/useWorkbenchStore';

export function HostSettingsCenterView() {
  const { language } = useI18n();
  const {
    streamPreset,
    updateStreamPreset,
    uiScale,
    setUiScale,
    autostartStatus,
    hostStatus,
    toggleAutostart,
    commitScopedConfigPatch,
    pickTransferDirectory,
  } = useWorkbenchStore();
  const mac = hostStatus?.os_family === 'macos';
  const linux = hostStatus?.os_family === 'linux';
  const startup = linux || mac ? tr('host.loginStartup') : tr('settings.startup');
  const [dirFeedback, setDirFeedback] = useState<UiText | null>(null);
  const dirInputRef = useRef<HTMLInputElement | null>(null);
  const {
    autoCheck,
    setAutoCheck, previews, setPreviews,
    checking: checkingUpdate,
    installing: installingUpdate,
    downloadPhase,
    downloadPercent,
    report: updateReport,
    feedback: updateFeedback,
    checkForUpdates,
    installUpdate,
    cancelInstall,
    openReleasePage,
  } = useAppUpdaterStore();

  return (
    <div className="flex flex-col gap-6">
      <Card className="flex flex-wrap items-center justify-between gap-3 p-4">
        <label className="flex w-full items-center justify-between gap-4 text-sm font-medium text-vd-fg">
          {tr('settings.language')}
          <SelectField ariaLabel={tr('settings.language')} className="w-52 max-w-full" value={language}
            onChange={value => void changeLanguage(normalizeLanguage(value))
              .catch(() => setDirFeedback({ id: 'settings.languageFailed' }))}
            options={[
              { value: 'system', label: tr('settings.followSystem') },
              { value: 'en', label: 'English' },
              { value: 'zh-CN', label: '简体中文' },
            ]} />
        </label>
      </Card>
      <ControllerSettingsCard />
      <Card className="p-4 flex flex-col gap-4">
        <div>
          <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('settings.incomingFiles')}</h2>
          <p className="text-xs text-vd-muted">{tr('settings.sharedFolder')}</p>
        </div>
        <input
          ref={dirInputRef}
          type="file"
          {...({ webkitdirectory: '' } as Record<string, string>)}
          className="hidden"
          onChange={(e) => {
            const first = e.target.files?.[0] as (File & { webkitRelativePath?: string }) | undefined;
            const folder = first?.webkitRelativePath?.split('/')[0]?.trim();
            if (folder) {
              const base = streamPreset.downloadDir.includes('\\')
                ? `C:\\Users\\Studio\\Downloads\\${folder}`
                : `/Users/Studio/Downloads/${folder}`;
              updateStreamPreset({ downloadDir: base });
              void commitScopedConfigPatch({ vsp_file_transfer_dir: base });
              setDirFeedback({ id: 'settings.savedFolder', args: [base] });
            }
            e.currentTarget.value = '';
          }}
        />
        <div className="flex flex-wrap items-end gap-2">
          <label className="flex-1 min-w-[220px] flex flex-col gap-1">
            <span className="text-xs font-medium text-vd-muted">{tr('settings.downloadFolder')}</span>
            <Input
              value={streamPreset.downloadDir}
              onChange={(e) => updateStreamPreset({ downloadDir: e.target.value })}
              className="font-mono text-xs"
            />
          </label>
          <Button
            variant="secondary"
            size="md"
            onClick={async () => {
              if (!hasTauriInternals() && dirInputRef.current) {
                dirInputRef.current.click();
              }
              const picked = await pickTransferDirectory(streamPreset.downloadDir);
              if (picked.ok && !picked.cancelled && picked.path.trim()) {
                const target = picked.path.trim();
                updateStreamPreset({ downloadDir: target });
                await commitScopedConfigPatch({ vsp_file_transfer_dir: target });
                setDirFeedback({ id: 'settings.savedDefault', args: [target] });
              }
            }}
          >{tr('settings.changeFolder')}</Button>
        </div>
        {dirFeedback && <p className="text-xs text-vd-secondary">{renderUiText(dirFeedback)}</p>}
      </Card>

      <Card className="p-4 flex flex-col gap-3">
        <h2 className="font-display text-sm font-semibold text-vd-fg">{tr('settings.general')}</h2>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[0.8125rem] font-medium text-vd-fg">{startup}</span>
              {autostartStatus?.service_registered && (
                <Badge tone="emerald">{tr('settings.serviceRegistered')}</Badge>
              )}
            </div>
            <span className="text-xs text-vd-muted">
              {mac ? tr('host.macLoginHint') : linux ? tr('host.loginStartupHint') : tr('settings.startupHint')}
            </span>
          </div>
          <Switch
            tone="primary"
            ariaLabel={startup}
            checked={Boolean(autostartStatus?.enabled)}
            onCheckedChange={(next) => void toggleAutostart(next)}
          />
        </div>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('update.autoCheck')}</span>
            <span className="text-xs text-vd-muted">{tr('update.autoCheckHint')}</span>
          </div>
          <Switch
            tone="primary"
            ariaLabel={tr('update.autoCheck')}
            checked={autoCheck}
            onCheckedChange={setAutoCheck}
          />
        </div>
        <div className="flex items-center justify-between gap-3 rounded-[6px] border border-vd-border/80 bg-vd-container p-3">
          <div className="min-w-0">
            <span className="block text-[0.8125rem] font-medium text-vd-fg">{tr('update.previews')}</span>
            <span className="text-xs text-vd-muted">{tr('update.previewsHint')}</span>
          </div>
          <Switch ariaLabel={tr('update.previews')} checked={previews}
            disabled={checkingUpdate || installingUpdate} onCheckedChange={setPreviews} />
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <label className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col gap-1.5">
            <span className="text-xs text-vd-muted">{tr('settings.interfaceScale')}</span>
            <SelectField
              ariaLabel={tr('settings.interfaceScale')}
              value={uiScale}
              onChange={(v) => setUiScale(v as UiScalePreset)}
              options={[
                { value: 'auto', label: tr('settings.system') },
                { value: '0.9', label: '90%' },
                { value: '1.0', label: '100%' },
                { value: '1.1', label: '110%' },
                { value: '1.25', label: '125%' },
              ]}
              className="h-8 text-xs"
            />
          </label>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1">
            <span className="text-xs text-vd-muted">{tr('settings.shortcut')}</span>
            <span className="font-mono text-xs font-medium text-vd-fg">Ctrl + Alt + M</span>
          </div>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1">
            <span className="text-xs text-vd-muted">{tr('settings.closeBehavior')}</span>
            <span className="text-xs font-medium text-vd-secondary">{mac ? tr('settings.macMenuBar') : tr('settings.minimizeToTray')}</span>
          </div>

          <div className="rounded-[6px] border border-vd-border/80 bg-vd-container p-3 flex flex-col justify-between gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs text-vd-muted">{tr('settings.version')}</span>
              <span className="font-mono text-xs font-medium text-vd-primary tabular-nums">
                v{updateReport ? releaseLabel(updateReport, true) : appVersion}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {updateReport?.has_update && updateReport.can_in_app_install ? (
                <>
                  <Button
                    variant="primary"
                    size="sm"
                    disabled={installingUpdate}
                    onClick={() => void installUpdate()}
                  >
                    {formatInstallProgressLabel(installingUpdate, downloadPhase, downloadPercent)}
                  </Button>
                  {installingUpdate && downloadPhase !== 'launching' && (
                    <Button variant="secondary" size="sm" onClick={() => void cancelInstall()}>
                      {tr('update.cancelDownload')}
                    </Button>
                  )}
                </>
              ) : updateReport?.has_update ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => void openReleasePage(updateReport.release_url)}
                >
                  {tr('update.openGithub')}
                </Button>
              ) : null}
              <Button
                variant="secondary"
                size="sm"
                disabled={checkingUpdate || installingUpdate}
                onClick={() => void checkForUpdates(true)}
              >
                {checkingUpdate ? tr('update.checking') : tr('update.checkNow')}
              </Button>
            </div>
          </div>
        </div>
        {updateFeedback && (
          <p className={`text-xs ${updateFeedback.isError ? 'text-vd-error' : 'text-vd-secondary'}`}>
            {updateFeedback.text}
          </p>
        )}
      </Card>

      <HostAdvancedCatalogPanel />
      <div className="flex justify-end"><ExitButton /></div>
    </div>
  );
}
