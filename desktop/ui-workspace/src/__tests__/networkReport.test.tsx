import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import { TraceMetrics } from '@/features/network/NetworkReportCard';
import { NetworkDiagnosticsView } from '@/features/network/NetworkDiagnosticsView';
import { initialMockBootstrap } from '@/lib/tauriMockFixture';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

afterEach(cleanup);
describe('NAT diagnostics', () => {
  it('keeps the short row and exposes the full current mapping and type on the card', () => {
    const original = useWorkbenchStore.getState().natDiagnostics;
    const mapping = 'STUN 公网反射地址 192.0.2.10:12345（网关未分配静态端口映射）';
    const type = '锥形 NAT';
    useWorkbenchStore.setState({
      natDiagnostics: {
        ...initialMockBootstrap.nat_diagnostics,
        nat_tier_label: type,
        upnp_pcp_status: mapping,
      },
    });
    try {
      const ui = render(<NetworkDiagnosticsView />);
      const row = ui.getByText(mapping);
      expect(row).toHaveClass('truncate');
      expect(row.closest('[title]')?.getAttribute('title')).toBe([type, mapping].join('\n'));
    } finally {
      cleanup();
      useWorkbenchStore.setState({ natDiagnostics: original });
    }
  });
});

describe('paired network statistics', () => {
  it('distinguishes zero from unavailable and pairs directional hop changes', () => {
    const pair = {
      sample: 17,
      utc_ms: 1234,
      host: { tx_kbps: 87500, lost_packets: 0, sent_packets: 99 },
      controller: { rx_kbps: 73330, dgram_reordered: 9, dgram_duplicates: 3, dgram_max_back: 6 },
      down_hops: 14,
      up_hops: 0,
      down_change: 2,
    };
    const ui = render(<TraceMetrics pair={pair} />);
    expect(ui.getByText('87.50 / 73.33')).toBeInTheDocument();
    expect(ui.getByText('9 / 3 / 6')).toBeInTheDocument();
    expect(ui.getByText('14 (+2) / 0')).toBeInTheDocument();
    expect(ui.getByText('0 / 99')).toBeInTheDocument();
    ui.rerender(<TraceMetrics pair={{ ...pair, controller: null, down_hops: null, up_hops: null }} />);
    expect(ui.getByText('87.50 / —')).toBeInTheDocument();
    expect(ui.queryByText('14 (+2) / 0')).toBeNull();
  });
});
