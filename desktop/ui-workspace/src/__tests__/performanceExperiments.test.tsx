import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { HostAdvancedCatalogPanel } from '@/features/host/HostAdvancedCatalogPanel';
import { performanceExperiments } from '@/features/host/performanceExperiments';
import { StreamPerformanceMetrics } from '@/features/network/StreamPerformanceMetrics';
import { ControllerExperiments } from '@/features/controller/ControllerExperiments';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

afterEach(cleanup);
describe('Opt-in desktop video experiments', () => {
  it('has one controller-owned editor and never writes host experiment defaults', () => {
    const host = render(<HostAdvancedCatalogPanel />);
    fireEvent.click(screen.getByRole('button', { name: '画面采集' }));
    expect(screen.queryAllByRole('switch', { name: / · bate$/ })).toHaveLength(0);
    host.unmount();

    const requests: number[] = [];
    const save = (bits: number) => requests.push(bits);
    const editor = render(<ControllerExperiments current={DEFAULT_STREAM_PRESET} save={save} />);
    fireEvent.click(screen.getByText(/高级设置 · 性能实验/));
    expect(screen.getAllByRole('switch')).toHaveLength(8);
    expect(screen.queryByRole('button', {name:'恢复全局设置'})).toBeNull();
    performanceExperiments.forEach(({ bit, name }, i) => {
      const control = screen.getByRole('switch', {name:'请求' + name});
      expect(bit).toBe(1 << i);
      expect(control).toHaveAttribute('aria-checked','false');
      fireEvent.click(control);
      expect(requests.at(-1)).toEqual(bit);
    });
    editor.rerender(<ControllerExperiments current={{...DEFAULT_STREAM_PRESET,experimentRequests:-1}} global={5} save={save} />);
    expect(screen.getByRole('switch',{name:'请求并行变化检测'})).toHaveAttribute('aria-checked','true');
    editor.rerender(<ControllerExperiments current={{...DEFAULT_STREAM_PRESET,experimentRequests:0}} global={5} save={save} />);
    expect(screen.getByRole('switch',{name:'请求并行变化检测'})).toHaveAttribute('aria-checked','false');
    fireEvent.click(screen.getByRole('button',{name:'恢复全局设置'}));
    expect(requests.at(-1)).toBe(-1);
  });

  it('never shows per-controller requests or the previous user in host diagnostics', () => {
    const { rerender, container } = render(<StreamPerformanceMetrics data={{
      requested_fps: 144, experiment_duration_ms: 17500,
      requested_experiments: 64, enabled_experiments: 64, used_experiments: 0,
    }} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<StreamPerformanceMetrics data={{
      requested_fps: 144, active_fps: 144, requested_experiments: 255,
      enabled_experiments: 151, used_experiments: 145, video_frames: 7, lan_patch_count: 14,
    }} />);
    expect(screen.queryByText(/本次性能实验|上次实验|已使用|条件不符/)).toBeNull();
    expect(screen.getByText(/本次会话发送 7 帧视频/)).toHaveTextContent('局域网局部更新 14 次');
  });

  it('distinguishes unavailable, unsupported, and supported capabilities by device', () => {
    const current = { ...DEFAULT_STREAM_PRESET, experimentRequests: 5 };
    const editor = render(<ControllerExperiments current={current} global={0} save={() => {}} />);
    fireEvent.click(screen.getByText(/高级设置 · 性能实验/));
    expect(screen.getAllByText('待检测')).toHaveLength(8);
    editor.rerender(<ControllerExperiments current={current} global={0} capabilities={1} save={() => {}} />);
    expect(screen.getAllByText('不支持')).toHaveLength(7);
    expect(screen.getByRole('switch', { name: '请求并行变化检测' })).toBeEnabled();
    expect(screen.getByRole('switch', { name: '请求融合颜色转换与缩放' })).toBeDisabled();
  });
});
