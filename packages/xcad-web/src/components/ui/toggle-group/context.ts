import type { InjectionKey, Ref } from 'vue';

export interface ToggleGroupContext {
  modelValue: Ref<string>;
  select: (val: string) => void;
}

export const TOGGLE_GROUP_KEY: InjectionKey<ToggleGroupContext> = Symbol('xcad-toggle-group');
