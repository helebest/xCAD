import type { InjectionKey } from 'vue';

export interface TabsSelectContext {
  select: (value: string) => void;
}

export const TABS_SELECT_KEY: InjectionKey<TabsSelectContext> = Symbol('xcad-tabs-select');
