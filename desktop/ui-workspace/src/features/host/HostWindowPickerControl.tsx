import { RefreshCw } from 'lucide-react';
import { Button, SelectField } from '@/components/ui/Primitives';
import type { HostCapturableWindow } from '@/features/host/vibepolloSettingsCatalog';
import { tr } from '@/i18n';
import { cn } from '@/lib/utils';

interface HostWindowPickerControlProps {
  label: string;
  hintId: string;
  currentHwnd: number;
  currentTitle: string;
  windows: HostCapturableWindow[];
  loading: boolean;
  onSelectWindow: (hwnd: number, title?: string) => void;
  onRefresh: () => void;
}

export function HostWindowPickerControl({
  label,
  hintId,
  currentHwnd,
  currentTitle,
  windows,
  loading,
  onSelectWindow,
  onRefresh,
}: HostWindowPickerControlProps) {
  const options = [
    { value: '0', label: tr('display.windowMatchByTitle') },
    ...windows.map((w) => ({
      value: String(w.hwnd),
      label: `${w.title}${w.process_name ? ` (${w.process_name})` : ''} · ${w.width}×${w.height}`,
    })),
  ];
  if (currentHwnd > 0 && !windows.some((w) => w.hwnd === currentHwnd)) {
    const title = currentTitle.trim();
    const hex = `0x${currentHwnd.toString(16).toUpperCase()}`;
    options.push({ value: String(currentHwnd), label: title ? `${title} (${hex})` : hex });
  }
  return (
    <div className="flex w-full sm:w-auto flex-wrap items-center justify-end gap-2">
      <SelectField
        ariaLabel={label}
        aria-describedby={hintId}
        className="w-full sm:w-64"
        value={String(currentHwnd)}
        options={options}
        onChange={(next) => {
          const hwnd = Number(next) || 0;
          const matched = windows.find((w) => w.hwnd === hwnd);
          onSelectWindow(hwnd, matched?.title);
        }}
      />
      <Button variant="outline" size="sm" disabled={loading} onClick={onRefresh}>
        <RefreshCw className={cn('h-3.5 w-3.5', loading && 'animate-spin')} />
        {tr('display.windowRefresh')}
      </Button>
    </div>
  );
}
