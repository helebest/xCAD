import type { InjectionKey, Ref } from 'vue';

export interface ToggleGroupContext {
  modelValue: Ref<string>;
  tabbableValue: Ref<string | null>;
  registerItem: (value: string, disabled: boolean) => void;
  unregisterItem: (value: string) => void;
  select: (val: string) => void;
}

export const TOGGLE_GROUP_KEY: InjectionKey<ToggleGroupContext> = Symbol('xcad-toggle-group');
