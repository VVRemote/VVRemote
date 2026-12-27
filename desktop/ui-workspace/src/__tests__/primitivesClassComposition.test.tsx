import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Badge, Button, Card, Input, LiveNotice, SelectField } from '@/components/ui/Primitives';
import { cn } from '@/lib/utils';

function classList(el: HTMLElement): string[] {
  return el.className.trim().split(/\s+/).filter(Boolean);
}

describe('cn and primitive class composition without tailwind-merge', () => {
  it('joins conditional classes via clsx', () => {
    expect(cn('px-3', false && 'hidden', ['text-xs', undefined], { 'font-mono': true, italic: false })).toBe(
      'px-3 text-xs font-mono',
    );
  });

  it('renders Button outlineDanger without conflicting text-vd-fg', () => {
    render(
      <Button variant="outlineDanger" size="sm" className="mr-auto">
        Remove
      </Button>,
    );
    const tokens = classList(screen.getByRole('button', { name: 'Remove' }));
    expect(tokens).toContain('bg-vd-container');
    expect(tokens).toContain('text-vd-error');
    expect(tokens).toContain('mr-auto');
    expect(tokens).not.toContain('text-vd-fg');
  });

  it('renders Badge compact size without conflicting default padding', () => {
    render(
      <Badge tone="emerald" size="compact">
        Live
      </Badge>,
    );
    const tokens = classList(screen.getByText('Live'));
    expect(tokens).toContain('px-2');
    expect(tokens).toContain('py-0');
    expect(tokens).not.toContain('px-2.5');
    expect(tokens).not.toContain('py-0.5');
  });

  it('renders Card surfaceClass override without conflicting base border, background, or text', () => {
    render(
      <Card surfaceClass="border-vd-error/45 bg-vd-error-box/40 text-vd-muted" className="p-4">
        Banner
      </Card>,
    );
    const tokens = classList(screen.getByText('Banner'));
    expect(tokens).toContain('border-vd-error/45');
    expect(tokens).toContain('bg-vd-error-box/40');
    expect(tokens).toContain('text-vd-muted');
    expect(tokens).not.toContain('border-vd-border');
    expect(tokens).not.toContain('bg-vd-low');
    expect(tokens).not.toContain('text-vd-fg');
  });

  it('renders LiveNotice tone overrides without conflicting text-vd-secondary', () => {
    const { rerender } = render(<LiveNotice tone="muted">Synced</LiveNotice>);
    let tokens = classList(screen.getByRole('status'));
    expect(tokens).toContain('text-vd-muted');
    expect(tokens).not.toContain('text-vd-secondary');

    rerender(<LiveNotice tone="primary">Testing</LiveNotice>);
    tokens = classList(screen.getByRole('status'));
    expect(tokens).toContain('text-vd-primary');
    expect(tokens).not.toContain('text-vd-secondary');
  });

  it('renders Input explicit size, textSize, surfaceClass, widthClass, and aria-invalid without conflicts', () => {
    const { rerender } = render(
      <Input
        aria-label="Port"
        size="sm"
        widthClass="w-28"
        surfaceClass="bg-vd-low text-vd-fg"
        className="font-mono text-right tabular-nums"
      />,
    );
    let tokens = classList(screen.getByLabelText('Port'));
    expect(tokens).toContain('h-8');
    expect(tokens).toContain('text-xs');
    expect(tokens).toContain('w-28');
    expect(tokens).toContain('bg-vd-low');
    expect(tokens).toContain('border-vd-outline');
    expect(tokens).toContain('focus:border-vd-primary');
    expect(tokens).toContain('focus:ring-vd-primary');
    expect(tokens).not.toContain('h-9');
    expect(tokens).not.toContain('text-[0.8125rem]');
    expect(tokens).not.toContain('w-full');
    expect(tokens).not.toContain('bg-vd-lowest');

    rerender(
      <Input
        aria-label="Port"
        aria-invalid={true}
        textSize="sm"
        widthClass="w-44 max-w-full"
        surfaceClass="bg-vd-container text-vd-muted"
      />,
    );
    tokens = classList(screen.getByLabelText('Port'));
    expect(tokens).toContain('h-9');
    expect(tokens).toContain('text-sm');
    expect(tokens).toContain('w-44');
    expect(tokens).toContain('bg-vd-container');
    expect(tokens).toContain('text-vd-muted');
    expect(tokens).toContain('border-vd-error');
    expect(tokens).toContain('focus:border-vd-error');
    expect(tokens).toContain('focus:ring-vd-error');
    expect(tokens).not.toContain('text-[0.8125rem]');
    expect(tokens).not.toContain('bg-vd-lowest');
    expect(tokens).not.toContain('text-vd-fg');
    expect(tokens).not.toContain('border-vd-outline');
    expect(tokens).not.toContain('focus:border-vd-primary');
    expect(tokens).not.toContain('focus:ring-vd-primary');
  });

  it('renders SelectField sm size without conflicting h-9 or text-[0.8125rem]', () => {
    render(
      <SelectField
        ariaLabel="Scale"
        size="sm"
        value="1.0"
        onChange={vi.fn()}
        options={[{ value: '1.0', label: '100%' }]}
      />,
    );
    const tokens = classList(screen.getByLabelText('Scale'));
    expect(tokens).toContain('h-8');
    expect(tokens).toContain('text-xs');
    expect(tokens).not.toContain('h-9');
    expect(tokens).not.toContain('text-[0.8125rem]');
  });
});
