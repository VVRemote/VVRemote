import type { KeyboardEvent } from 'react';

export function moveSelection(event: KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
  const radio = event.currentTarget.getAttribute('role') === 'radiogroup';
  const choices = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(radio ? 'button[role=radio]:enabled' : 'button[role=tab]:enabled'));
  const index = choices.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  const { key } = event;
  let next = index;
  if (key === 'Home') next = 0;
  else if (key === 'End') next = choices.length - 1;
  else if (key === 'ArrowLeft' || (radio && key === 'ArrowUp')) next--;
  else if (key === 'ArrowRight' || (radio && key === 'ArrowDown')) next++;
  else return;
  event.preventDefault();
  const item = choices[(next + choices.length) % choices.length];
  if (item === choices[index]) return;
  item.focus();
  item.click();
}
