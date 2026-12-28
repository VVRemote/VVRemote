import {
  getConfigFieldDefinition as sharedField,
  type ConfigFieldDefinition,
  type ConfigFieldSchemaContext,
} from '../../web/configs/configFieldSchema.ts';

export { prettifyConfigKey } from '../../web/configs/configFieldSchema.ts';
export type {
  ConfigFieldDefinition,
  ConfigFieldKind,
  ConfigFieldSchemaContext,
} from '../../web/configs/configFieldSchema.ts';

export function getConfigFieldDefinition(
  key: string,
  ctx: ConfigFieldSchemaContext,
): ConfigFieldDefinition {
  if (key !== 'virtual_display_max_clients') return sharedField(key, ctx);

  // Classic infers this numeric field even without a saved value. The main
  // UI defines its limits on the display settings page instead.
  const field = sharedField(key, { ...ctx, defaultValue: 4 });
  if (field.kind !== 'number' && field.kind !== 'slider') return field;
  return { ...field, min: 1, max: 8, step: 1, precision: 0, placeholder: '4' };
}
