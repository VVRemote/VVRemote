import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ControllerExperiments } from '@/features/controller/ControllerExperiments';
import { DEFAULT_STREAM_PRESET } from '@/store/workbenchTypes';

describe('controller-owned experiment availability', () => {
  it('disables unsupported choices without writing back or erasing saved preferences', () => {
    const current = { ...DEFAULT_STREAM_PRESET, experimentRequests: 127 };
    const save = vi.fn();
    const ui = render(<ControllerExperiments current={current} global={0} capabilities={0} save={save} />);
    fireEvent.click(screen.getByText(/高级设置 · 性能实验/));
    expect(screen.getAllByText('不支持')).toHaveLength(8);
    for (const item of screen.getAllByRole('switch')) {
      expect(item).toBeDisabled();
      fireEvent.click(item);
    }
    expect(save).not.toHaveBeenCalled();
    ui.rerender(<ControllerExperiments current={current} global={0} capabilities={255} save={save} />);
    expect(screen.queryByText('不支持')).toBeNull();
    expect(screen.getAllByRole('switch', {checked: true})).toHaveLength(7);
    fireEvent.click(screen.getByRole('switch', {name: '请求窗口移动与滚动复用'}));
    expect(save).toHaveBeenCalledWith(95);
    expect(current.experimentRequests).toBe(127);
  });

  it('keeps the global template independent of capabilities on one host', () => {
    const save = vi.fn();
    render(<ControllerExperiments current={DEFAULT_STREAM_PRESET} capabilities={0} save={save} />);
    fireEvent.click(screen.getByText(/高级设置 · 性能实验/));
    expect(screen.queryByText('不支持')).toBeNull();
    expect(screen.queryByText('待检测')).toBeNull();
    for (const item of screen.getAllByRole('switch')) expect(item).toBeEnabled();
    fireEvent.click(screen.getByRole('switch', {name: '请求并行变化检测'}));
    expect(save).toHaveBeenCalledWith(1);
  });
});
